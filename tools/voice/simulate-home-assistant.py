import asyncio
import glob
import math
import os
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from aioesphomeapi import APIClient, VoiceAssistantEventType as E, VoiceAssistantTimerEventType as T

OUT = os.environ["SIM_OUT"]
CUE_BYTES = 2 * 16000 * 160 // 1000
ERROR_TONE_BYTES = 2 * 16000 * 320 // 1000
CHIME_BYTES = 3 * 2 * 16000 * 1030 // 1000
TUNING_DELAY_BYTES = 2 * 16000 * 5 // 1000
starts = asyncio.Queue()
audio = []
stops = []
finished = []
failed = []
states = {}
refuse = []


def handle_state(state):
    states[state.key] = state


async def handle_start(conversation_id, flags, audio_settings, wake_word_phrase):
    await starts.put((conversation_id, flags))
    if refuse:
        refuse.pop()
        return None
    return 0


async def handle_stop(abort):
    stops.append(abort)


async def handle_audio(data, data2=None):
    audio.append(data)


async def handle_announcement_finished(message):
    finished.append(message.success)


def tone(seconds):
    return b"".join(struct.pack("<h", int(8000 * math.sin(2 * math.pi * 500 * i / 16000))) for i in range(int(16000 * seconds)))


def wav(rate, seconds):
    samples = b"".join(struct.pack("<h", int(3000 * math.sin(2 * math.pi * 600 * i / rate))) for i in range(int(rate * seconds)))
    return b"RIFF" + struct.pack("<I", 0xFFFFFFFF) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, rate, rate * 2, 2, 16) + b"data" + struct.pack("<I", 0xFFFFFFFF) + samples


MEDIA = {"/chime.wav": wav(48000, 0.25), "/message.wav": wav(16000, 0.3), "/message.mp3": b"ID3\x04" + bytes(400)}
MISSING = {"/broken.wav": 4096}


class Media(BaseHTTPRequestHandler):
    def do_GET(self):
        body = MEDIA.get(self.path, MEDIA["/message.wav"] if self.path in MISSING else None)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body) + MISSING.get(self.path, 0)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def serve_media():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Media)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}"


def check(name, condition):
    print(("ok   " if condition else "FAIL ") + name, flush=True)
    if not condition:
        failed.append(name)


async def wait_for(predicate, timeout=5):
    for _ in range(int(timeout / 0.05)):
        if predicate():
            return True
        await asyncio.sleep(0.05)
    return False


def recorders():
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
    return sorted(glob.glob(OUT + "/played-*.raw"))


def error_tone_after(before, timeout=1.5):
    return wait_for(lambda: len(played()) > before and os.path.getsize(played()[-1]) == ERROR_TONE_BYTES + TUNING_DELAY_BYTES, timeout)


def mixer_calls():
    try:
        return open(OUT + "/amixer.args").read().splitlines()
    except OSError:
        return []


async def announce(client, media_id, timeout):
    try:
        return await asyncio.wait_for(client.send_voice_assistant_announcement_await_response(media_id, timeout, "Test"), timeout)
    except asyncio.TimeoutError:
        return None


async def next_start(cli, timeout=5):
    start = await asyncio.wait_for(starts.get(), timeout)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_START, {})
    return start


async def main():
    check("volume applied at start", mixer_calls()[:1] == ["-q -c Pro sset Master playback 220"])
    cli = APIClient("127.0.0.1", 6053, None)
    await cli.connect(login=True)
    info = await cli.device_info()
    check("feature flags 31", info.voice_assistant_feature_flags == 31)
    entities, _ = await cli.list_entities_services()
    names = {e.object_id: e for e in entities}
    check("voice entities listed", {"voice_assistant", "microphone_gain", "listen", "wake_sound", "follow_up_listening", "thinking_sound", "filler_words", "wake_word_sensitivity", "speaker_volume", "voice_status"} <= names.keys())
    cli.subscribe_states(handle_state)
    status = lambda: getattr(states.get(names["voice_status"].key), "state", None)
    unsubscribe = cli.subscribe_voice_assistant(
        handle_start=handle_start, handle_stop=handle_stop, handle_audio=handle_audio, handle_announcement_finished=handle_announcement_finished
    )

    conv, flags = await next_start(cli)
    check("wake word run starts with USE_WAKE_WORD", flags == 2 and conv == "")
    check("status listening for the wake word", await wait_for(lambda: status() == "Listening for the wake word"))
    check("audio streams", await wait_for(lambda: len(audio) >= 10))
    check("chunks are 1024 bytes", all(len(a) == 1024 for a in audio))
    samples = struct.unpack("<512h", audio[-1])
    check("dc removed and tone present", abs(sum(samples) / 512) < 300 and max(samples) > 2000)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_WAKE_WORD_START, {})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_WAKE_WORD_END, {})
    check("wake sound plays", await wait_for(lambda: bool(played()) and os.path.getsize(played()[-1]) == CUE_BYTES + TUNING_DELAY_BYTES))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_START, {})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    await asyncio.sleep(0.3)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    check("audio end sent after VAD end", await wait_for(lambda: stops == [False]))
    count = len(audio)
    await asyncio.sleep(0.4)
    check("no audio after VAD end", len(audio) == count)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_END, {"text": "zapni svetlo"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "0"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(7)
    check("no new run while the answer is generated", starts.empty())
    pcm = tone(1.0)
    for i in range(0, len(pcm), 1024):
        cli.send_voice_assistant_audio(pcm[i:i + 1024])
        await asyncio.sleep(0.029)
    await asyncio.sleep(0.2)
    check("no new run while the answer plays", starts.empty())
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_STREAM_END, {})
    conv, flags = await next_start(cli)
    check("next wake word run after the answer", flags == 2)
    check("answer played completely", os.path.getsize(played()[-1]) == len(pcm) + TUNING_DELAY_BYTES)
    check("answer finished reported", finished == [True])

    cli.button_command(names["listen"].key)
    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("listen button aborts the wake word run and starts at speech", flags == 0 and stops[-1] is True)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.2)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_START, {})
    before = len(audio)
    check("a late run end of the aborted run does not end the new one", await wait_for(lambda: len(audio) >= before + 10) and stops[-1] is True)
    before = len(played())
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_ERROR, {"code": "stt-no-text-recognized", "message": "x"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("back to wake word after an error", flags == 2)
    check("an error plays the error tone", await wait_for(lambda: len(played()) > before and os.path.getsize(played()[-1]) == ERROR_TONE_BYTES + TUNING_DELAY_BYTES))
    check("a run without an answer is reported finished", finished == [True, True])
    stopped = len(stops)
    check("a run Home Assistant never starts is stopped after 5 s", await wait_for(lambda: len(stops) > stopped and stops[-1] is True, 7))
    conv, flags = await next_start(cli, 5)
    check("and retried after the backoff", flags == 2)
    for _ in range(2):
        cli.send_voice_assistant_event(E.VOICE_ASSISTANT_ERROR, {"code": "no_wake_word", "message": "x"})
        cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
        asked = time.monotonic()
        conv, flags = await next_start(cli, 12)
    check("a wake word engine that stops at once backs off", time.monotonic() - asked >= 3)
    check("and the status says the wake word is not working", await wait_for(lambda: status() == "Wake word not working in Home Assistant", 1))

    before = len(played())
    cli.send_voice_assistant_timer_event(T.VOICE_ASSISTANT_TIMER_FINISHED, "t1", "pizza", 60, 0, False)
    check("timer finished rings", await wait_for(lambda: len(played()) == before + 1))
    check("microphone sends silence while the speaker plays", await wait_for(lambda: audio[-1] == bytes(1024), 2))

    cfg = await cli.get_voice_assistant_configuration(5)
    check("configuration answered", cfg.max_active_wake_words == 2 and not cfg.available_wake_words and not cfg.active_wake_words)

    media = serve_media()
    check("the timer chime ends", await wait_for(lambda: os.path.getsize(played()[-1]) == CHIME_BYTES + TUNING_DELAY_BYTES, 5))
    await asyncio.sleep(0.5)
    check("a wake word run streams before the announcement", starts.empty() and await wait_for(lambda: bool(recorders())))
    before, stopped, reported = len(played()), len(stops), len(finished)
    announced = asyncio.ensure_future(cli.send_voice_assistant_announcement_await_response(media + "/message.wav", 10, "Test", preannounce_media_id=media + "/chime.wav"))
    check("an announcement stops the wake word run", await wait_for(lambda: len(stops) > stopped))
    response = await asyncio.wait_for(announced, 10)
    check("no run starts during the announcement", starts.empty())
    check("an announcement is reported played", response.success and finished[reported:] == [True])
    plays = played()[before:]
    args = open(OUT + "/aplay.args").read().splitlines()[-2:]
    check("the chime and the message play in their own formats", len(plays) == 2 and "-r 48000 -c 1" in args[0] and "-r 16000 -c 1" in args[1])
    check("each part plays completely", [os.path.getsize(path) for path in plays] == [24000 + 480, 9600 + 160])
    conv, flags = await next_start(cli)
    check("the wake word run starts again after it", flags == 2)
    before = len(played())
    response = await asyncio.wait_for(cli.send_voice_assistant_announcement_await_response(media + "/message.mp3", 10, "Test"), 10)
    check("an announcement that is not WAV is reported failed", not response.success)
    check("and plays the error tone", await error_tone_after(before, 2))
    conv, flags = await next_start(cli)
    before = len(played())
    response = await asyncio.wait_for(cli.send_voice_assistant_announcement_await_response(media + "/broken.wav", 10, "Test"), 10)
    check("an announcement whose download breaks off is reported failed", not response.success)
    check("and plays the error tone", await error_tone_after(before, 2))
    conv, flags = await next_start(cli)
    before = len(played())
    open(OUT + "/aplay.hang", "w").close()
    asked = time.monotonic()
    response = await asyncio.wait_for(cli.send_voice_assistant_announcement_await_response(media + "/message.wav", 20, "Test"), 20)
    hung = not os.path.exists(OUT + "/aplay.hang")
    if not hung:
        os.remove(OUT + "/aplay.hang")
    check("an announcement whose speaker does not finish is reported failed after the grace", hung and not response.success and time.monotonic() - asked >= 5)
    check("and plays the error tone", await error_tone_after(before, 2))
    conv, flags = await next_start(cli)
    before = len(played())
    open(OUT + "/aplay.fail", "w").close()
    response = await asyncio.wait_for(cli.send_voice_assistant_announcement_await_response(media + "/message.wav", 10, "Test"), 10)
    check("a short announcement whose player exits with an error is reported failed", not os.path.exists(OUT + "/aplay.fail") and not response.success)
    check("and plays the error tone", await error_tone_after(before, 2))
    conv, flags = await next_start(cli)

    cli.number_command(names["microphone_gain"].key, 6)
    cli.number_command(names["speaker_volume"].key, 40)
    cli.switch_command(names["wake_sound"].key, False)
    await asyncio.sleep(0.3)
    stored = open("/data/wallview/voice").read()
    check("settings stored", "gain=6" in stored and "volume=40" in stored and "wake-sound=off" in stored and "follow-up=off" in stored)
    check("volume applied", mixer_calls()[-1] == "-q -c Pro sset Master playback 176")

    cli.select_command(names["voice_assistant"].key, "Off")
    stopped = len(stops)
    check("off stops the run", await wait_for(lambda: len(stops) > stopped))
    check("off closes the microphone", await wait_for(lambda: not recorders()))
    info = await asyncio.wait_for(cli.device_info(), 2)
    check("off keeps the connection and the satellite", info.voice_assistant_feature_flags == 31)
    cli.button_command(names["listen"].key)
    await asyncio.sleep(0.5)
    check("off ignores the button", starts.empty())
    check("status off", await wait_for(lambda: status() == "Off"))
    cli.select_command(names["voice_assistant"].key, "Button only")
    await asyncio.sleep(0.5)
    check("button only keeps the microphone closed while idle", starts.empty() and not recorders())
    check("status waiting for the button", await wait_for(lambda: status() == "Waiting for the Listen button"))
    cli.switch_command(names["wake_sound"].key, True)
    await asyncio.sleep(0.2)
    cli.button_command(names["listen"].key)
    before = len(played())
    conv, flags = await next_start(cli)
    started = time.monotonic()
    check("button only starts at speech", flags == 0 and await wait_for(lambda: bool(recorders())))
    cue_played = await wait_for(lambda: len(played()) > before)
    check("the cue waits until the microphone has settled", cue_played and time.monotonic() - started >= 0.24)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    check("the microphone closes after speech in button only", await wait_for(lambda: not recorders()))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.3)
    cli.button_command(names["listen"].key)
    conv, flags = await next_start(cli)
    check("the microphone opens again at once", flags == 0 and await wait_for(lambda: bool(recorders()), 1))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c2", "continue_conversation": "1"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(1)
    check("without follow-up listening a question starts no run", starts.empty())
    check("and the microphone stays closed", not recorders())
    before = len(played())
    cli.button_command(names["listen"].key)
    await next_start(cli)
    check("the wake sound plays", await wait_for(lambda: len(played()) > before))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_ERROR, {"code": "stt-stream-failed", "message": "x"})
    check("an error during the wake sound plays the error tone after it", await error_tone_after(before + 1, 3))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.3)
    refuse.append(True)
    before = len(played())
    cli.button_command(names["listen"].key)
    await asyncio.wait_for(starts.get(), 5)
    check("a refused Listen start plays the error tone at once", await error_tone_after(before))
    before = len(played())
    stopped = len(stops)
    cli.button_command(names["listen"].key)
    await asyncio.wait_for(starts.get(), 2)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_ERROR, {"code": "stt-provider-missing", "message": "x"})
    check("an error before RUN_START stops the run and plays the error tone at once", await error_tone_after(before) and len(stops) > stopped)
    await asyncio.sleep(0.5)
    cli.select_command(names["follow_up_listening"].key, "After questions")
    cli.switch_command(names["wake_sound"].key, False)
    await asyncio.sleep(0.3)
    stored = open("/data/wallview/voice").read()
    check("follow-up listening stored", "follow-up=on" in stored and "wake-sound=off" in stored)
    cli.button_command(names["listen"].key)
    conv, flags = await next_start(cli)
    check("a press starts a new conversation", flags == 0 and conv == "")
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c3", "continue_conversation": "1"})
    before = len(played())
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    conv, flags = await next_start(cli)
    check("with follow-up listening a question starts a follow-up run", flags == 0 and conv == "c3")
    cue_played = await wait_for(lambda: len(played()) > before and os.path.getsize(played()[-1]) == CUE_BYTES + TUNING_DELAY_BYTES)
    check("a follow-up run plays the wake sound even when it is off", cue_played)
    stopped = len(stops)
    before = len(played())
    started = time.monotonic()
    check("a run nobody speaks in is aborted after 3.5 s of open microphone", await wait_for(lambda: len(stops) > stopped, 7) and stops[-1] is True and time.monotonic() - started >= 3.5)
    check("and plays the error tone", await wait_for(lambda: len(played()) > before and os.path.getsize(played()[-1]) == ERROR_TONE_BYTES + TUNING_DELAY_BYTES))
    check("and closes the microphone", await wait_for(lambda: not recorders()))
    cases = (
        ("a word Home Assistant's VAD missed ends the stream at the deadline", "3000 1 1.5", False, 3.3, 5),
        ("a quiet word Home Assistant's VAD missed ends the stream at the deadline", "60 1 1.5", False, 3.3, 5),
        ("speech that starts just before the deadline ends 1 s after it, not at the deadline", "3000 3.4 5.4", False, 6.0, 7.5),
        ("two knocks are no speech", "3000 1 1.032\n3000 2 2.032", True, 3.3, 5),
    )
    for name, segments, abort, earliest, latest in cases:
        open(OUT + "/arecord.word", "w").write(segments + "\n")
        await asyncio.sleep(0.5)
        cli.button_command(names["listen"].key)
        conv, flags = await next_start(cli)
        stopped = len(stops)
        started = time.monotonic()
        ended = await wait_for(lambda: len(stops) > stopped, 9) and stops[-1] is abort
        elapsed = time.monotonic() - started
        check(name, ended and earliest <= elapsed <= latest)
        if not (ended and earliest <= elapsed <= latest):
            print(f"     ended={ended} abort={stops[-1]} after {elapsed:.2f} s", flush=True)
        if not abort:
            cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
        await wait_for(lambda: not recorders())
    os.remove(OUT + "/arecord.word")
    await asyncio.sleep(0.5)
    cli.button_command(names["listen"].key)
    conv, flags = await next_start(cli)
    stopped = len(stops)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_START, {})
    await asyncio.sleep(5)
    check("after Home Assistant's VAD start the panel leaves the end to Home Assistant", len(stops) == stopped and bool(recorders()))
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    check("and ends at its VAD end", await wait_for(lambda: len(stops) > stopped) and stops[-1] is False)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.5)
    cli.button_command(names["listen"].key)
    await next_start(cli)
    check("a Listen run is open before leaving", await wait_for(lambda: bool(recorders()), 2))
    before = len(played())
    unsubscribe()
    check("leaving during a run plays the error tone", await error_tone_after(before))
    check("leaving closes the microphone", await wait_for(lambda: not recorders()))
    before = len(played())
    cli.button_command(names["listen"].key)
    check("a press without a voice session plays the error tone", await error_tone_after(before))
    cli.subscribe_voice_assistant(handle_start=handle_start, handle_stop=handle_stop, handle_audio=handle_audio, handle_announcement_finished=handle_announcement_finished)
    await asyncio.sleep(0.5)
    other = APIClient("127.0.0.1", 6053, None)
    await other.connect(login=True)
    other.subscribe_voice_assistant(handle_start=handle_start, handle_stop=handle_stop, handle_audio=handle_audio, handle_announcement_finished=handle_announcement_finished)
    await asyncio.sleep(0.5)
    response = await announce(cli, media + "/message.wav", 3)
    check("a replaced session refuses an announcement at once", response is not None and not response.success)
    response = await announce(other, media + "/message.wav", 10)
    check("the session that replaced it plays one", response is not None and response.success)
    await other.disconnect()
    await cli.disconnect()
    check("disconnect closes the microphone", await wait_for(lambda: not recorders()))
    print("failed:", ", ".join(failed) if failed else "none")
    sys.exit(1 if failed else 0)


asyncio.run(main())

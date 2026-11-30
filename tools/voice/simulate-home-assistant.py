import asyncio, math, struct, sys, glob, os
from aioesphomeapi import APIClient, VoiceAssistantEventType as E, VoiceAssistantTimerEventType as T

OUT = os.environ["SIM_OUT"]
starts = asyncio.Queue()
audio = []
stops = []


async def handle_start(conversation_id, flags, audio_settings, wake_word_phrase):
    await starts.put((conversation_id, flags))
    return 0


async def handle_stop(abort):
    stops.append(abort)


async def handle_audio(data, data2=None):
    audio.append(data)


def tone(seconds):
    return b"".join(struct.pack("<h", int(8000 * math.sin(2 * math.pi * 500 * i / 16000))) for i in range(int(16000 * seconds)))


failed = []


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


async def main():
    cli = APIClient("127.0.0.1", 6053, None)
    await cli.connect(login=True)
    info = await cli.device_info()
    check("feature flags 15", info.voice_assistant_feature_flags == 15)
    entities, _ = await cli.list_entities_services()
    names = {e.object_id: e for e in entities}
    check("voice entities listed", {"voice_assistant", "microphone_gain", "listen"} <= names.keys())
    cli.subscribe_voice_assistant(handle_start=handle_start, handle_stop=handle_stop, handle_audio=handle_audio)

    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("wake word run starts with USE_WAKE_WORD", flags == 2 and conv == "")
    check("audio streams", await wait_for(lambda: len(audio) >= 10))
    check("chunks are 1024 bytes", all(len(a) == 1024 for a in audio))
    samples = struct.unpack("<512h", audio[-1])
    check("dc removed and tone present", abs(sum(samples) / 512) < 300 and max(samples) > 2000)
    for event in (E.VOICE_ASSISTANT_RUN_START, E.VOICE_ASSISTANT_WAKE_WORD_START, E.VOICE_ASSISTANT_WAKE_WORD_END,
                  E.VOICE_ASSISTANT_STT_START, E.VOICE_ASSISTANT_STT_VAD_START):
        cli.send_voice_assistant_event(event, {})
    await asyncio.sleep(0.3)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_VAD_END, {})
    check("audio end sent after VAD end", await wait_for(lambda: stops == [False]))
    count = len(audio)
    await asyncio.sleep(0.4)
    check("no audio after VAD end", len(audio) == count)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_STT_END, {"text": "zapni svetlo"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_INTENT_END, {"conversation_id": "c1", "continue_conversation": "0"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_START, {"text": "ok"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_END, {"url": "http://ha/x.wav"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_STREAM_START, {})
    pcm = tone(1.0)
    for i in range(0, len(pcm), 1024):
        cli.send_voice_assistant_audio(pcm[i:i + 1024])
        await asyncio.sleep(0.029)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    await asyncio.sleep(0.2)
    check("no new run while the answer plays", starts.empty())
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_TTS_STREAM_END, {})
    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("next wake word run after the answer", flags == 2)
    check("answer played completely", bool(played()) and os.path.getsize(played()[-1]) == len(pcm))

    cli.button_command(names["listen"].key)
    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("listen button aborts the wake word run and starts at speech", flags == 0 and stops[-1] is True)
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_ERROR, {"code": "stt-no-text-recognized", "message": "x"})
    cli.send_voice_assistant_event(E.VOICE_ASSISTANT_RUN_END, {})
    conv, flags = await asyncio.wait_for(starts.get(), 5)
    check("back to wake word after an error", flags == 2)

    before = len(played())
    cli.send_voice_assistant_timer_event(T.VOICE_ASSISTANT_TIMER_FINISHED, "t1", "pizza", 60, 0, False)
    check("timer finished rings", await wait_for(lambda: len(played()) == before + 1))

    cfg = await cli.get_voice_assistant_configuration(5)
    check("configuration answered", cfg.max_active_wake_words == 0 and not cfg.available_wake_words)

    cli.number_command(names["microphone_gain"].key, 6)
    await asyncio.sleep(0.3)
    check("gain stored", "gain=6" in open("/data/wallview/voice").read())

    cli.select_command(names["voice_assistant"].key, "Off")
    try:
        await asyncio.sleep(1.5)
        await asyncio.wait_for(cli.device_info(), 2)
        closed = False
    except Exception:
        closed = True
    check("switching off closes the connection", closed)
    cli2 = APIClient("127.0.0.1", 6053, None)
    await cli2.connect(login=True)
    info = await cli2.device_info()
    entities, _ = await cli2.list_entities_services()
    voice_ids = {e.object_id for e in entities} & {"voice_assistant", "microphone_gain", "listen"}
    check("off: no satellite flags, only the select", info.voice_assistant_feature_flags == 0 and voice_ids == {"voice_assistant"})
    await asyncio.sleep(1)
    check("microphone closed after off", not recorders())
    await cli2.disconnect()
    print("failed:", ", ".join(failed) if failed else "none")
    sys.exit(1 if failed else 0)


asyncio.run(main())

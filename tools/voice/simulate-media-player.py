import asyncio
import glob
import math
import os
import ssl
import struct
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from aioesphomeapi import APIClient, MediaPlayerCommand as C, MediaPlayerState as S, VoiceAssistantTimerEventType as T

OUT = os.environ["SIM_OUT"]
failed = []
states = {}


def wav(rate, seconds):
    header = b"RIFF\xff\xff\xff\xffWAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, rate, rate * 2, 2, 16) + b"data\xff\xff\xff\xff"
    samples = b"".join(struct.pack("<h", int(3000 * math.sin(2 * math.pi * 440 * i / rate))) for i in range(int(rate * seconds)))
    return header, samples


SHORT = wav(48000, 1.0)
LONG = wav(48000, 30.0)
TUNING_DELAY_BYTES = 2 * 48000 * 5 // 1000
BEEP = wav(16000, 0.5)
FILES = {"/short.wav": SHORT, "/long.wav": LONG, "/beep.wav": BEEP}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.path == "/moved.wav":
            self.send_response(302)
            self.send_header("Location", "/short.wav")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path not in FILES:
            self.send_error(404)
            return
        header, samples = FILES[self.path]
        body = header + samples
        self.send_response(200)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        try:
            for start in range(0, len(body), 2048):
                part = body[start:start + 2048]
                self.wfile.write(b"%x\r\n%s\r\n" % (len(part), part))
            self.wfile.write(b"0\r\n\r\n")
        except (BrokenPipeError, ConnectionResetError):
            pass

    def log_message(self, *args):
        pass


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


def players(rate):
    found = []
    for cmdline in glob.glob("/proc/[0-9]*/cmdline"):
        try:
            argv = open(cmdline, "rb").read().split(b"\0")
        except OSError:
            continue
        if len(argv) > 1 and argv[1].endswith(b"bin/aplay") and str(rate).encode() in argv:
            found.append(cmdline)
    return found


def played():
    return sorted(glob.glob(OUT + "/played-*.raw"))


def last_mixer_call():
    return open(OUT + "/amixer.args").read().splitlines()[-1]


def untrusted_https_server():
    key, certificate = OUT + "/tls.key", OUT + "/tls.crt"
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1",
         "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-keyout", key, "-out", certificate],
        check=True, capture_output=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificate, key)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


async def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    try:
        secure_server = untrusted_https_server()
    except (OSError, subprocess.CalledProcessError) as error:
        secure_server = None
        check(f"untrusted https server starts ({error})", False)

    cli = APIClient("127.0.0.1", 6053, None)
    await cli.connect(login=True)
    entities, _ = await cli.list_entities_services()
    names = {e.object_id: e for e in entities}
    speaker = names.get("speaker")
    check("speaker listed", speaker is not None and speaker.name == "Speaker")
    formats = {(f.format, f.sample_rate, f.num_channels, f.sample_bytes, int(f.purpose)) for f in speaker.supported_formats}
    check("wav 48 kHz mono for music and announcements", formats == {("wav", 48000, 1, 2, 0), ("wav", 48000, 1, 2, 1)})
    check("pause, volume, mute, play media, stop, play, browse and announce", speaker.feature_flags == 1 | 4 | 8 | 512 | 1024 | 4096 | 16384 | 131072 | 1048576)
    key = speaker.key
    cli.subscribe_states(lambda state: states.__setitem__(state.key, state))
    cli.subscribe_voice_assistant(handle_start=lambda *args: asyncio.sleep(0, 0), handle_stop=lambda abort: asyncio.sleep(0))
    state = lambda: getattr(states.get(key), "state", None)
    check("idle at start", await wait_for(lambda: state() == S.IDLE))

    before = len(played())
    cli.media_player_command(key, media_url=base + "/short.wav")
    check("playing after play_media", await wait_for(lambda: state() == S.PLAYING, 2))
    check("idle when the stream ends", await wait_for(lambda: state() == S.IDLE, 5))
    check("played at 48 kHz mono", open(OUT + "/aplay.args").read().splitlines()[-1].endswith("-r 48000 -c 1"))
    check("every sample played", len(played()) == before + 1 and os.path.getsize(played()[-1]) == len(SHORT[1]) + TUNING_DELAY_BYTES)
    tuning = names["speaker_tuning"].key
    check("speaker tuning on by default", await wait_for(lambda: getattr(states.get(tuning), "state", None) is True, 2))
    cli.switch_command(tuning, False)
    check("speaker tuning switched off", await wait_for(lambda: getattr(states.get(tuning), "state", None) is False, 2))
    before = len(played())
    cli.media_player_command(key, media_url=base + "/short.wav")
    check("untuned stream played", await wait_for(lambda: state() == S.PLAYING, 2) and await wait_for(lambda: state() == S.IDLE, 5))
    untuned = open(played()[-1], "rb").read() if len(played()) == before + 1 else b""
    check("without tuning the samples are unchanged", untuned == bytes(TUNING_DELAY_BYTES) + SHORT[1])
    cli.switch_command(tuning, True)
    check("speaker tuning switched on again", await wait_for(lambda: getattr(states.get(tuning), "state", None) is True, 2))

    cli.media_player_command(key, media_url=base + "/moved.wav")
    check("a redirect is followed", await wait_for(lambda: state() == S.PLAYING, 2) and await wait_for(lambda: state() == S.IDLE, 5))

    cli.media_player_command(key, volume=0.25)
    check("volume sets Master", await wait_for(lambda: last_mixer_call() == "-q -c Pro sset Master playback 156", 2))
    check("volume reported", await wait_for(lambda: abs(states[key].volume - 0.25) < 0.01, 2))
    check("speaker volume follows", await wait_for(lambda: getattr(states.get(names["speaker_volume"].key), "state", None) == 25, 2))
    cli.media_player_command(key, command=C.VOLUME_UP)
    check("volume up by 5", await wait_for(lambda: abs(states[key].volume - 0.30) < 0.01, 2))
    cli.media_player_command(key, command=C.MUTE)
    check("muted", await wait_for(lambda: states[key].muted, 2))
    cli.media_player_command(key, command=C.UNMUTE)
    check("unmuted", await wait_for(lambda: not states[key].muted, 2))

    cli.media_player_command(key, media_url=base + "/long.wav")
    check("long stream playing", await wait_for(lambda: state() == S.PLAYING and bool(players(48000)), 2))
    await asyncio.sleep(0.5)
    cli.media_player_command(key, command=C.PAUSE)
    check("paused", await wait_for(lambda: state() == S.PAUSED, 2))
    check("pause frees the speaker", await wait_for(lambda: not players(48000), 2))
    before = len(played())
    cli.media_player_command(key, command=C.PLAY)
    check("play resumes", await wait_for(lambda: state() == S.PLAYING and len(played()) == before + 1, 2))
    check("resumed stream continues", await wait_for(lambda: os.path.getsize(played()[-1]) > 48000, 3))

    cli.send_voice_assistant_timer_event(T.VOICE_ASSISTANT_TIMER_FINISHED, "t1", "pizza", 60, 0, False)
    check("a timer chime pauses the music", await wait_for(lambda: state() == S.PAUSED and bool(players(16000)) and not players(48000), 2))
    check("the music resumes after the chime", await wait_for(lambda: state() == S.PLAYING and bool(players(48000)), 8))

    cli.media_player_command(key, media_url=base + "/beep.wav", announcement=True)
    check("the announcement plays at its own rate", await wait_for(lambda: bool(players(16000)) and not players(48000), 2))
    check("an announcement is reported as playing", state() == S.PLAYING)
    check("the music resumes after the announcement", await wait_for(lambda: state() == S.PLAYING and bool(players(48000)), 5))

    cli.media_player_command(key, command=C.STOP)
    check("stop is idle", await wait_for(lambda: state() == S.IDLE, 2))
    check("stop frees the speaker", await wait_for(lambda: not players(48000), 2))

    cli.media_player_command(key, media_url=base + "/missing.wav")
    check("a missing stream ends idle", await wait_for(lambda: state() == S.IDLE and not players(48000), 3))
    if secure_server:
        before = played()
        cli.media_player_command(key, media_url=f"https://localhost:{secure_server.server_address[1]}/long.wav")
        await asyncio.sleep(1.5)
        check("https with an untrusted certificate is refused and idle", state() == S.IDLE and played() == before)
    info = await asyncio.wait_for(cli.device_info(), 2)
    check("the agent still answers", bool(info.name))
    await cli.disconnect()
    server.shutdown()
    if secure_server:
        secure_server.shutdown()
    print("failed:", ", ".join(failed) if failed else "none")
    sys.exit(1 if failed else 0)


asyncio.run(main())

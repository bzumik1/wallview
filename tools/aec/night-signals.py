import argparse
import array
import hashlib
import itertools
import json
import math
import os
import random
import re
import shlex
import subprocess
import sys
import wave

RATE = 48000
SEED = 165
FULL16 = 32768.0
FULL32 = 2147483648.0
BLOCK = RATE // 20
PDM_SKIP_S = 0.4
CAPTURE_MARGIN_S = 3
PLAY_DELAY_S = 1.0
AGENT_SEED = SEED * 10 + 2
AGENT_RATE = 16000
BENCH_BYTES_PER_S = RATE * (8 * 4 + 2 * 2)
AGENT_PDM = {"device": "hw:CARD=PDM,DEV=0", "format": "S32_LE", "rate": 16000, "channels": 4, "width": 4}
AGENT_PRO = {"device": "hw:CARD=Pro,DEV=0", "format": "S16_LE", "rate": 48000, "channels": 2, "width": 2}
AGENT_PERIOD_US = 32000
AGENT_BUFFER_US = 256000
AGENT_BYTES_PER_S = AGENT_PDM["rate"] * AGENT_PDM["channels"] * AGENT_PDM["width"] + AGENT_PRO["rate"] * AGENT_PRO["channels"] * AGENT_PRO["width"]
AGENT_SILENCE_S = 8
AGENT_EVENT_AT_S = 5
MASTERS = (168, 200)
GATE_BAND_HZ = (300.0, 7000.0)
GATE_WINDOW_S = 1.0
GATE_HOP_S = 0.1
GATE_LEAD_S = 0.5
GATE_FRAME_S = 0.25
GATE_FILTERS = (("high", GATE_BAND_HZ[0], 8), ("low", GATE_BAND_HZ[1], 4))
MATCH_HOP_S = 0.001
MATCH_WINDOW_S = 0.005
MATCH_HIGH_PASS_HZ = 100.0
MATCH_SEARCH_S = (0.5, 2.5)
MATCH_COARSE = 5
MATCH_FINE_S = 0.005
MATCH_NOISE_QUANTILE = 0.1
MATCH_NOISE_MARGIN_DB = 3.0
MATCH_LOOPBACK_DB = -2.0
MATCH_BEFORE_ACTION_S = 0.5
MATCH_MIN_CORRELATION = 0.6
MATCH_MIN_MARGIN = 0.1
MATCH_AWAY_S = 0.1
BANDS = ["300-7000", "300-500", "500-1000", "1000-2000", "2000-4000", "4000-7000"]


def db(value):
    return 20.0 * math.log10(value) if value > 0 else -200.0


def master_db(master):
    return (master - 255) * 0.375


def write_wav(path, mono):
    ints = array.array("h", (max(-32767, min(32767, int(round(v * 32767.0)))) for v in mono))
    if sys.byteorder != "little":
        ints.byteswap()
    stereo = array.array("h", bytes(4 * len(ints)))
    stereo[0::2] = ints
    stereo[1::2] = ints
    with wave.open(path, "wb") as out:
        out.setnchannels(2)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(stereo.tobytes())


def read_wav(path):
    with wave.open(path, "rb") as src:
        channels, width, rate, frames = src.getnchannels(), src.getsampwidth(), src.getframerate(), src.getnframes()
        raw = src.readframes(frames)
    if width not in (2, 4):
        raise wave.Error(f"{8 * width}-bit samples are not supported")
    data = array.array({2: "h", 4: "i"}[width])
    data.frombytes(raw)
    if sys.byteorder != "little":
        data.byteswap()
    return channels, width, rate, data


def fade(signal, seconds):
    length = min(int(seconds * RATE), len(signal) // 2)
    for index in range(length):
        gain = 0.5 - 0.5 * math.cos(math.pi * index / length)
        signal[index] *= gain
        signal[-1 - index] *= gain
    return signal


def one_pole_high_pass(signal, hz):
    rc = 1.0 / (2.0 * math.pi * hz)
    a = rc / (rc + 1.0 / RATE)
    out, y, previous = [], 0.0, 0.0
    for x in signal:
        y = a * (y + x - previous)
        previous = x
        out.append(y)
    return out


def one_pole_low_pass(signal, hz):
    rc = 1.0 / (2.0 * math.pi * hz)
    alpha = (1.0 / RATE) / (rc + 1.0 / RATE)
    out, y = [], 0.0
    for x in signal:
        y += alpha * (x - y)
        out.append(y)
    return out


def pink(count, rng):
    b0 = b1 = b2 = b3 = b4 = b5 = b6 = 0.0
    out = []
    for _ in range(count):
        w = rng.gauss(0.0, 1.0)
        b0 = 0.99886 * b0 + w * 0.0555179
        b1 = 0.99332 * b1 + w * 0.0750759
        b2 = 0.96900 * b2 + w * 0.1538520
        b3 = 0.86650 * b3 + w * 0.3104856
        b4 = 0.55000 * b4 + w * 0.5329522
        b5 = -0.7616 * b5 - w * 0.0168980
        out.append(b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362)
        b6 = w * 0.115926
    return one_pole_high_pass(out, 40.0)


def rms(values):
    return math.sqrt(math.fsum(v * v for v in values) / len(values)) if values else 0.0


def log_sweep(seconds=4.0, low=50.0, high=20000.0, peak_dbfs=-9.0, tail=1.0):
    amplitude = 10 ** (peak_dbfs / 20.0)
    ratio = math.log(high / low)
    count = int(seconds * RATE)
    signal = [
        amplitude * math.sin(2.0 * math.pi * low * seconds / ratio * (math.exp(i / RATE / seconds * ratio) - 1.0))
        for i in range(count)
    ]
    fade(signal, 0.05)
    return signal + [0.0] * int(tail * RATE)


def pink_bursts(rng, rms_dbfs, bursts=3, burst_s=1.2, gap_s=0.6, crest_db=11.0, tail=1.0):
    target = 10 ** (rms_dbfs / 20.0)
    ceiling = 10 ** ((rms_dbfs + crest_db) / 20.0)
    signal = []
    for index in range(bursts):
        burst = pink(int(burst_s * RATE), rng)
        scale = target / rms(burst)
        burst = [max(-ceiling, min(ceiling, v * scale)) for v in burst]
        signal += fade(burst, 0.03)
        signal += [0.0] * int((gap_s if index < bursts - 1 else tail) * RATE)
    return signal


def syllabic_envelope(rng, count):
    envelope = [0.0] * count
    seconds = count / RATE
    t = 0.2
    while t < seconds - 0.6:
        phrase_end = min(t + rng.uniform(1.5, 3.0), seconds - 0.3)
        while t < phrase_end:
            length = rng.uniform(0.12, 0.30)
            amplitude = rng.uniform(0.35, 1.0)
            start, size = int(t * RATE), int(length * RATE)
            for index in range(size):
                if start + index < count:
                    envelope[start + index] = amplitude * math.sin(math.pi * index / size) ** 2
            t += length + rng.uniform(0.02, 0.08)
        t += rng.uniform(0.3, 0.7)
    return envelope


def speech_shaped(rng, seconds=12.0, peak_dbfs=-3.0, tail=1.0):
    count = int(seconds * RATE)
    noise = one_pole_low_pass(one_pole_high_pass(one_pole_high_pass(pink(count, rng), 120.0), 120.0), 800.0)
    envelope = syllabic_envelope(rng, count)
    signal = [n * e for n, e in zip(noise, envelope)]
    scale = 10 ** (peak_dbfs / 20.0) / max(abs(v) for v in signal)
    signal = fade([v * scale for v in signal], 0.05)
    return signal + [0.0] * int(tail * RATE)


def scaled(signal, peak_dbfs):
    peak = max(abs(v) for v in signal)
    factor = 10 ** (peak_dbfs / 20.0) / peak
    return [v * factor for v in signal]


def limited(signal, rms_dbfs, ceiling_dbfs):
    threshold = 1e-4 * max(abs(v) for v in signal)
    active = [v for v in signal if abs(v) > threshold]
    factor = 10 ** (rms_dbfs / 20.0) / rms(active)
    ceiling = 10 ** (ceiling_dbfs / 20.0)
    return [ceiling * math.tanh(v * factor / ceiling) for v in signal]


def raised_edges(signal, seconds):
    length = min(int(seconds * RATE), len(signal) // 2)
    for index in range(length):
        gain = 0.5 - 0.5 * math.cos(math.pi * index / length)
        signal[index] *= gain
        signal[-1 - index] *= gain
    return signal


def tone_mix(frequencies, seconds, edge_s=0.005):
    count = int(seconds * RATE)
    signal = [math.fsum(math.sin(2.0 * math.pi * f * i / RATE) for f in frequencies) for i in range(count)]
    return raised_edges(signal, edge_s)


def chime():
    partials = ((1.0, 1.0), (2.0, 0.4), (2.76, 0.3), (4.07, 0.1))
    notes = ((0.0, 659.25), (0.55, 523.25), (1.4, 659.25), (1.95, 523.25))
    length = int(2.95 * RATE)
    signal = [0.0] * length
    for start_s, root in notes:
        start = int(start_s * RATE)
        for index in range(min(int(1.0 * RATE), length - start)):
            t = index / RATE
            attack = min(1.0, index / (0.002 * RATE))
            value = math.fsum(a * math.exp(-t * (2.9 + 1.5 * k)) * math.sin(2.0 * math.pi * root * k * t) for k, a in partials)
            signal[start + index] += attack * value
    return raised_edges(signal, 0.01)


def dtmf_ring():
    pairs = {"1": (697, 1209), "6": (770, 1477), "5": (770, 1336), "0": (941, 1336), "9": (852, 1477), "#": (941, 1477)}
    signal = []
    for digit in "1650 9#".replace(" ", ""):
        signal += tone_mix(pairs[digit], 0.1)
        signal += [0.0] * int(0.08 * RATE)
    signal += [0.0] * int(0.32 * RATE)
    for index in range(2):
        signal += tone_mix((400.0, 450.0), 0.4, 0.01)
        if index == 0:
            signal += [0.0] * int(0.2 * RATE)
    return signal


def music(rng):
    chords = ((261.63, 329.63, 392.0), (220.0, 261.63, 329.63), (174.61, 220.0, 261.63), (196.0, 246.94, 293.66))
    beat_s = 0.25
    length = int(4.0 * RATE)
    signal = [0.0] * length
    for bar, chord in enumerate(chords):
        start = int(bar * RATE)
        voices = list(chord) + [chord[0] / 2.0]
        for index in range(int(RATE)):
            t = index / RATE
            envelope = min(1.0, t / 0.01) * math.exp(-t * 1.2)
            value = 0.0
            for voice_index, f in enumerate(voices):
                weight = 1.3 if voice_index == len(voices) - 1 else 1.0
                value += weight * math.fsum(math.sin(2.0 * math.pi * f * n * t) / (n * n) for n in range(1, 7))
            signal[start + index] += 0.25 * envelope * value
    for beat in range(int(4.0 / beat_s)):
        start = int(beat * beat_s * RATE)
        if beat % 2 == 0:
            for index in range(int(0.12 * RATE)):
                t = index / RATE
                signal[start + index] += 0.9 * math.exp(-t * 30.0) * math.sin(2.0 * math.pi * (55.0 + 60.0 * math.exp(-t * 40.0)) * t)
        hat = one_pole_high_pass([rng.gauss(0.0, 1.0) for _ in range(int(0.03 * RATE))], 5000.0)
        for index, v in enumerate(hat):
            signal[start + index] += 0.12 * math.exp(-index / (0.008 * RATE)) * v
    return raised_edges(signal, 0.02)


def voiced_speech(rng, seconds):
    vowels = ((730, 1090, 2440), (530, 1840, 2480), (270, 2290, 3010), (570, 840, 2410), (300, 870, 2240), (660, 1720, 2410))
    count = int(seconds * RATE)
    envelope = syllabic_envelope(rng, count)
    excitation = [0.0] * count
    formants = [vowels[0]] * count
    phase = 0.0
    index = 0
    while index < count:
        length = int(rng.uniform(0.1, 0.28) * RATE)
        f0_start, f0_end = rng.uniform(105.0, 220.0), rng.uniform(95.0, 230.0)
        vowel = vowels[rng.randrange(len(vowels))]
        noisy = rng.random() < 0.25
        for offset in range(min(length, count - index)):
            f0 = f0_start + (f0_end - f0_start) * offset / length
            phase += f0 / RATE
            pulse = 1.0 if phase >= 1.0 else 0.0
            phase -= math.floor(phase)
            excitation[index + offset] = (0.4 * rng.gauss(0.0, 1.0) if noisy else pulse - f0 / RATE)
            formants[index + offset] = vowel
        index += length
    voiced = [0.0] * count
    for slot in range(3):
        block = int(0.02 * RATE)
        filtered = []
        state = [0.0, 0.0]
        for start in range(0, count, block):
            hz = formants[start][slot]
            r = math.exp(-math.pi * (80.0 + 40.0 * slot) / RATE)
            a1 = -2.0 * r * math.cos(2.0 * math.pi * hz / RATE)
            a2 = r * r
            for x in excitation[start:start + block]:
                y = (1.0 - r) * x - a1 * state[0] - a2 * state[1]
                state[1], state[0] = state[0], y
                filtered.append(y)
        weight = (1.0, 0.6, 0.35)[slot]
        voiced = [v + weight * f for v, f in zip(voiced, filtered)]
    voiced = one_pole_high_pass(voiced, 120.0)
    return [v * e for v, e in zip(voiced, envelope)]


def assemble(parts, lead_s=1.0, tail_s=1.5):
    signal = [0.0] * int(lead_s * RATE)
    sections = []
    for label, kind, piece, gap_s in parts:
        start = len(signal)
        signal += piece
        sections.append({"label": label, "class": kind, "start_s": round(start / RATE, 4), "end_s": round(len(signal) / RATE, 4)})
        signal += [0.0] * int(gap_s * RATE)
    signal += [0.0] * int(tail_s * RATE)
    return signal, sections


def agent_material(tonal=True):
    rng = random.Random(AGENT_SEED)
    bell = chime()
    tones = dtmf_ring()
    song = music(rng)
    speech = [fade(voiced_speech(rng, seconds), 0.05) for seconds in (8.0, 6.0, 8.0, 8.0)]
    ring = [("chime", "tonal", scaled(bell, -6.0), 1.0), ("dtmf_ring", "tonal", scaled(tones, -6.0), 1.0)]
    quiet_ring = [("chime", "tonal", scaled(bell, -18.0), 1.0), ("dtmf_ring", "tonal", scaled(tones, -18.0), 1.0)]
    if not tonal:
        ring = quiet_ring = []
    files = {}
    files["agent168.wav"] = assemble(ring + [
        ("music", "music", scaled(song, -5.0), 1.0),
        ("speech", "speech", limited(speech[0], -21.0, -7.0), 0.0),
    ])
    files["agent200.wav"] = assemble(quiet_ring + [
        ("speech", "speech", limited(speech[1], -33.0, -19.0), 0.0),
    ])
    files["agent_step.wav"] = assemble([("speech", "speech", limited(speech[2], -30.0, -19.6), 0.0)])
    files["agent_restart.wav"] = assemble([("speech", "speech", limited(speech[3], -21.0, -7.0), 0.0)])
    return files


def generate(args):
    os.makedirs(args.dir, exist_ok=True)
    rng = random.Random(SEED)
    write_wav(os.path.join(args.dir, "sweep.wav"), log_sweep())
    write_wav(os.path.join(args.dir, "pink_lo.wav"), pink_bursts(rng, -24.0))
    write_wav(os.path.join(args.dir, "pink_hi.wav"), pink_bursts(rng, -14.0))
    write_wav(os.path.join(args.dir, "far_off.wav"), speech_shaped(rng))
    sections = {}
    for name, (signal, parts) in agent_material(not args.no_tonal).items():
        write_wav(os.path.join(args.dir, name), signal)
        sections[name] = parts
    with open(os.path.join(os.path.dirname(os.path.abspath(args.dir)), "sections.json"), "w") as out:
        json.dump(sections, out, indent=2)


def file_levels(path):
    channels, width, rate, data = read_wav(path)
    if channels != 2 or width != 2 or rate != RATE:
        raise SystemExit(f"{path}: expected 48 kHz stereo S16, got {rate} Hz {channels} ch {8 * width} bit")
    left = [v / FULL16 for v in data[0::2]]
    peak = max(abs(v) for v in data) / FULL16
    threshold = 10 ** (-80 / 20.0)
    loud = [i for i, v in enumerate(left) if abs(v) > threshold]
    span = (loud[-1] - loud[0] + 1) / RATE if loud else 0.0
    blocks = [left[i:i + BLOCK] for i in range(0, len(left), BLOCK)]
    active = [b for b in blocks if rms(b) > 10 ** (-60 / 20.0)]
    active_rms = rms([v for b in active for v in b])
    window = RATE // 10
    loudest = max((rms(left[i:i + window]) for i in range(0, max(len(left) - window, 0) + 1, window // 2)), default=0.0)
    return {
        "duration_s": round(len(left) / RATE, 3),
        "sound_start_s": round(loud[0] / RATE, 3) if loud else 0.0,
        "sound_s": round(span, 3),
        "peak_dbfs": round(db(peak), 2),
        "active_rms_dbfs": round(db(active_rms), 2),
        "rms100_max_dbfs": round(db(loudest), 2),
    }


def entry(name, source, master, kind="bench", at="-", action="-", value="-"):
    return {"name": name, "source": source, "master": master, "kind": kind, "at": at, "action": action, "value": value}


def plan_entries(variants, master):
    pass1 = [entry(n, f, master) for n, f in (("silence_a", "-"), ("sweep_1", "sweep.wav"), ("pinklo_1", "pink_lo.wav"), ("pinkhi_1", "pink_hi.wav"), ("far_off_1", "far_off.wav"))]
    if variants:
        pass1 += [entry("far_cur_1", "far_cur.wav", master), entry("far_r2m_1", "far_r2m.wav", master)]
    pass2 = [entry(n, f, master) for n, f in (("sweep_2", "sweep.wav"), ("pinklo_2", "pink_lo.wav"), ("pinkhi_2", "pink_hi.wav"), ("far_off_2", "far_off.wav"), ("silence_b", "-"))]
    pass3 = [
        entry("agent_silence_a", "-", MASTERS[0], "agent"),
        entry("agent_168", "agent168.wav", MASTERS[0], "agent"),
        entry("agent_200", "agent200.wav", MASTERS[1], "agent"),
        entry("agent_step", "agent_step.wav", MASTERS[0], "agent", AGENT_EVENT_AT_S, "step", MASTERS[1]),
        entry("agent_restart", "agent_restart.wav", MASTERS[0], "agent", AGENT_EVENT_AT_S, "restart"),
        entry("agent_silence_b", "-", MASTERS[0], "agent"),
    ]
    return {"pass1": pass1, "pass2": pass2, "pass3": pass3}


def agent_arguments(spec):
    return f"-q -D {spec['device']} -t raw -f {spec['format']} -r {spec['rate']} -c {spec['channels']} -F {AGENT_PERIOD_US} -B {AGENT_BUFFER_US}"


def source_constant(text, pattern, path, failures):
    match = re.search(pattern, text)
    if not match:
        failures.append(f"agent source: {pattern} not found in {path}")
        return None
    return match.group(1).replace("_", "")


def check_agent_arguments(root, runner):
    failures = []
    texts = {}
    for name in ("microphone.rs", "audio.rs", "echo.rs"):
        path = os.path.join(root, "agent", "src", "voice", name)
        try:
            with open(path) as src:
                texts[name] = src.read()
        except OSError as error:
            failures.append(f"agent source: {error}")
            return failures
    found = {
        ("pdm", "rate"): source_constant(texts["microphone.rs"], r"pub const SAMPLE_RATE: u32 = ([0-9_]+);", "microphone.rs", failures),
        ("pdm", "channels"): source_constant(texts["microphone.rs"], r"pub const CAPTURE_CHANNELS: usize = ([0-9_]+);", "microphone.rs", failures),
        ("pdm", "device"): source_constant(texts["audio.rs"], r'const CAPTURE_DEVICE: &str = "([^"]+)";', "audio.rs", failures),
        ("pdm", "format"): source_constant(texts["audio.rs"], r'CAPTURE_DEVICE, "-t", "raw", "-f", "([A-Z0-9_]+)"', "audio.rs", failures),
        ("pro", "format"): source_constant(texts["audio.rs"], r'REFERENCE_DEVICE, "-t", "raw", "-f", "([A-Z0-9_]+)"', "audio.rs", failures),
        ("pro", "device"): source_constant(texts["echo.rs"], r'pub const REFERENCE_DEVICE: &str = "([^"]+)";', "echo.rs", failures),
        ("pro", "rate"): source_constant(texts["echo.rs"], r"pub const REFERENCE_RATE: u32 = ([0-9_]+);", "echo.rs", failures),
        ("pro", "channels"): source_constant(texts["echo.rs"], r"pub const REFERENCE_CHANNELS: usize = ([0-9_]+);", "echo.rs", failures),
        ("both", "period"): source_constant(texts["echo.rs"], r'pub const PERIOD_MICROSECONDS: &str = "([0-9]+)";', "echo.rs", failures),
        ("both", "buffer"): source_constant(texts["echo.rs"], r'pub const BUFFER_MICROSECONDS: &str = "([0-9]+)";', "echo.rs", failures),
    }
    expected = {
        ("pdm", "rate"): AGENT_PDM["rate"], ("pdm", "channels"): AGENT_PDM["channels"], ("pdm", "device"): AGENT_PDM["device"], ("pdm", "format"): AGENT_PDM["format"],
        ("pro", "rate"): AGENT_PRO["rate"], ("pro", "channels"): AGENT_PRO["channels"], ("pro", "device"): AGENT_PRO["device"], ("pro", "format"): AGENT_PRO["format"],
        ("both", "period"): AGENT_PERIOD_US, ("both", "buffer"): AGENT_BUFFER_US,
    }
    for key, value in expected.items():
        if found[key] is not None and found[key].replace("_", "") != str(value).replace("_", ""):
            failures.append(f"agent source: {key[0]} {key[1]} is {found[key]}, the night runner uses {value}")
    if runner is not None:
        try:
            with open(runner) as src:
                text = src.read()
        except OSError as error:
            failures.append(f"runner: {error}")
            return failures
        for spec in (AGENT_PDM, AGENT_PRO):
            if f"arecord {agent_arguments(spec)} " not in text:
                failures.append(f"runner: arecord {agent_arguments(spec)} not found in {runner}")
    return failures


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as src:
        for chunk in iter(lambda: src.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def entry_seconds(levels, item, silence_s):
    if item["source"] == "-":
        return AGENT_SILENCE_S if item["kind"] == "agent" else silence_s
    return math.ceil(levels[item["source"]]["duration_s"]) + CAPTURE_MARGIN_S


def entry_bytes(item, seconds):
    rate = AGENT_BYTES_PER_S if item["kind"] == "agent" else BENCH_BYTES_PER_S
    extra = 0
    if item["action"] == "restart":
        extra = (seconds - item["at"] - 1) * AGENT_PRO["rate"] * AGENT_PRO["channels"] * AGENT_PRO["width"]
    return seconds * rate + extra


def plan(args):
    signals = os.path.join(args.stage, "signals")
    levels = {name: file_levels(os.path.join(signals, name)) for name in sorted(os.listdir(signals)) if name.endswith(".wav")}
    passes = plan_entries(args.variants, args.master)
    failures = check_agent_arguments(args.root, os.path.join(args.stage, "run.sh"))
    played_at = {}
    for entries in passes.values():
        for item in entries:
            if item["source"] != "-":
                masters = [item["master"]] + ([item["value"]] if item["action"] == "step" else [])
                played_at[item["source"]] = max([played_at.get(item["source"], 0)] + masters)
    for name, level in levels.items():
        master = played_at.get(name, args.master)
        gain = master_db(master)
        dac_peak = level["peak_dbfs"] + gain
        dac_rms = level["active_rms_dbfs"] + gain
        dac_rms100 = level["rms100_max_dbfs"] + gain
        level["master"] = master
        level["dac_peak_db"] = round(dac_peak, 2)
        level["dac_rms_db"] = round(dac_rms, 2)
        level["dac_rms100_db"] = round(dac_rms100, 2)
        if dac_peak > args.max_dac_peak:
            failures.append(f"{name}: DAC peak {dac_peak:.1f} dB > {args.max_dac_peak} at Master {master}")
        if dac_rms > args.max_dac_rms:
            failures.append(f"{name}: DAC active RMS {dac_rms:.1f} dB > {args.max_dac_rms} at Master {master}")
        if dac_rms100 > args.max_dac_rms100:
            failures.append(f"{name}: DAC 100 ms RMS {dac_rms100:.1f} dB > {args.max_dac_rms100} at Master {master}")
    total_sound = 0.0
    sound_per_pass = {}
    need_bytes = {}
    for pass_name, entries in passes.items():
        lines = []
        sound = 0.0
        need = 0
        for item in entries:
            if item["source"] != "-" and item["source"] not in levels:
                failures.append(f"{pass_name}: missing {item['source']}")
                continue
            if item["master"] not in MASTERS or (item["action"] == "step" and item["value"] not in MASTERS):
                failures.append(f"{item['name']}: Master outside {MASTERS}")
            seconds = entry_seconds(levels, item, args.silence_s)
            if item["source"] != "-":
                sound += levels[item["source"]]["sound_s"]
                if item["action"] != "-" and not 1 <= item["at"] <= seconds - 4:
                    failures.append(f"{item['name']}: event at {item['at']} s outside the capture")
            item["seconds"] = seconds
            need += entry_bytes(item, seconds)
            lines.append(f"{item['name']} {item['source']} {item['master']} {seconds} {item['kind']} {item['at']} {item['action']} {item['value']}\n")
        with open(os.path.join(args.stage, f"{pass_name}.txt"), "w") as out:
            out.writelines(lines)
        sound_per_pass[pass_name] = round(sound, 2)
        need_bytes[pass_name] = need
        total_sound += sound
    if total_sound > args.max_sound:
        failures.append(f"total sound {total_sound:.1f} s > {args.max_sound} s")
    need_kb = max(need_bytes.values()) // 1024 + 1
    with open(os.path.join(args.stage, "need_kb.txt"), "w") as out:
        out.write(f"{need_kb}\n")
    with open(os.path.join(args.stage, "signals.sha256"), "w") as out:
        for name in levels:
            out.write(f"{sha256(os.path.join(signals, name))}  signals/{name}\n")
    sections = load_json(os.path.join(args.stage, "sections.json")) or {}
    manifest = {
        "master": args.master,
        "master_db": master_db(args.master),
        "limits": {"dac_peak_db": args.max_dac_peak, "dac_rms_db": args.max_dac_rms, "dac_rms100_db": args.max_dac_rms100, "sound_s": args.max_sound},
        "total_sound_s": round(total_sound, 2),
        "sound_per_pass_s": sound_per_pass,
        "capture_bytes_per_pass": need_bytes,
        "agent_arguments": {"pdm": agent_arguments(AGENT_PDM), "pro": agent_arguments(AGENT_PRO)},
        "signals": levels,
        "sections": sections,
        "plan": passes,
        "failures": failures,
    }
    with open(args.manifest, "w") as out:
        json.dump(manifest, out, indent=2)
    for name, level in levels.items():
        print(f"{name:18s} {level['duration_s']:6.2f} s  sound {level['sound_s']:5.2f} s  peak {level['peak_dbfs']:6.1f} dBFS  rms {level['active_rms_dbfs']:6.1f} dBFS  Master {level['master']}  DAC peak {level['dac_peak_db']:6.1f} dB  rms {level['dac_rms_db']:6.1f} dB  100 ms {level['dac_rms100_db']:6.1f} dB")
    print("sound per pass " + ", ".join(f"{k} {v:.1f} s" for k, v in sound_per_pass.items()) + f", total {total_sound:.1f} s")
    print("captures per pass " + ", ".join(f"{k} {v / 1e6:.1f} MB" for k, v in need_bytes.items()))
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    return 1 if failures else 0


def channel_stats(data, channels, channel, full, skip):
    values = data[skip * channels + channel::channels]
    if not values:
        return {"peak_dbfs": -200.0, "rms_dbfs": -200.0, "clipped": 0}
    peak = max(max(values), -min(values))
    limit = int(full * 0.999)
    clipped = sum(1 for v in values if v >= limit or v <= -limit)
    return {
        "peak_dbfs": round(db(peak / full), 2),
        "rms_dbfs": round(db(math.sqrt(math.fsum(float(v) * v for v in values) / len(values)) / full), 2),
        "clipped": clipped,
    }


def biquad(kind, hz, q, rate):
    omega = 2.0 * math.pi * hz / rate
    alpha = math.sin(omega) / (2.0 * q)
    cos = math.cos(omega)
    a0 = 1.0 + alpha
    if kind == "low":
        b = ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0)
    else:
        b = ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0)
    return tuple(v / a0 for v in b) + (-2.0 * cos / a0, (1.0 - alpha) / a0)


def butterworth_q(order):
    return [1.0 / (2.0 * math.cos(math.pi * (2 * k - 1) / (2 * order))) for k in range(1, order // 2 + 1)]


def band_limited(values, rate):
    for kind, hz, order in GATE_FILTERS:
        for q in butterworth_q(order):
            b0, b1, b2, a1, a2 = biquad(kind, hz, q, rate)
            x1 = x2 = y1 = y2 = 0.0
            filtered = []
            for x in values:
                y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
                x2, x1, y2, y1 = x1, x, y1, y
                filtered.append(y)
            values = filtered
    return values


def loudest_rms_dbfs(values, rate):
    window = min(int(GATE_WINDOW_S * rate), len(values))
    if window == 0:
        return -200.0
    starts = list(range(0, len(values) - window + 1, int(GATE_HOP_S * rate)))
    if starts[-1] != len(values) - window:
        starts.append(len(values) - window)
    energy = [0.0] + list(itertools.accumulate(v * v for v in values))
    loudest = max(energy[i + window] - energy[i] for i in starts)
    return round(db(math.sqrt(max(loudest, 0.0) / window)), 2)


def median_frame_dbfs(values, rate):
    frame = int(GATE_FRAME_S * rate)
    levels = sorted(db(rms(values[i:i + frame])) for i in range(0, len(values) - frame + 1, frame))
    if not levels:
        return -200.0
    middle = len(levels) // 2
    return round(levels[middle] if len(levels) % 2 else (levels[middle - 1] + levels[middle]) / 2, 2)


def band_levels(data, channels, channel, full, start_s, end_s, rate=RATE):
    lead = int(max(start_s - GATE_LEAD_S, min(start_s, PDM_SKIP_S)) * rate)
    first = int(start_s * rate)
    last = int(end_s * rate)
    values = [v / full for v in data[lead * channels + channel:last * channels:channels]]
    filtered = band_limited(values, rate)[first - lead:]
    return {"band_loudest_dbfs": loudest_rms_dbfs(filtered, rate), "band_median_dbfs": median_frame_dbfs(filtered, rate)}


def read_raw(path, width):
    data = array.array({2: "h", 4: "i"}[width])
    with open(path, "rb") as src:
        raw = src.read()
    data.frombytes(raw[:len(raw) // width * width])
    if sys.byteorder != "little":
        data.byteswap()
    return data


def capture_stats(path, expected_channels, expected_width, seconds, window=None, raw_rate=None, picks=None):
    if not os.path.isfile(path):
        return {"present": False}
    if raw_rate:
        channels, width, rate, data = expected_channels, expected_width, raw_rate, read_raw(path, expected_width)
    else:
        channels, width, rate, data = read_wav(path)
    frames = len(data) // channels
    full = FULL16 if width == 2 else FULL32
    skip = int(PDM_SKIP_S * rate)
    result = {
        "present": True,
        "format_ok": channels == expected_channels and width == expected_width and rate == (raw_rate or RATE),
        "frames": frames,
        "complete": frames >= 0.95 * seconds * rate,
    }
    for channel in picks or ((0,) if expected_channels == 2 else (2, 3)):
        result[f"ch{channel}"] = channel_stats(data, channels, channel, full, skip)
        start, end = window or (PDM_SKIP_S + GATE_LEAD_S, frames / rate)
        result[f"ch{channel}"].update(band_levels(data, channels, channel, full, start, end, rate))
    return result


def read_status(path):
    values = {}
    try:
        with open(path) as src:
            for line in src:
                key, _, value = line.partition(":")
                if value:
                    values.setdefault(key.strip(), value.strip())
    except OSError:
        return None
    return values


def stream_start(values):
    try:
        return float(values["trigger_time"])
    except (KeyError, TypeError, ValueError):
        return None


def agent_files(base, name):
    files = {"pdm": os.path.join(base, f"pdm_{name}.raw"), "pro": os.path.join(base, f"pro_{name}.raw"), "pro_b": os.path.join(base, f"pro_{name}_b.raw")}
    status = {key: read_status(os.path.join(base, f"status_{name}_{key}.txt")) for key in ("pdm", "pro", "pro_b")}
    return files, status


def check_agent_capture(name, item, base, window, failures):
    files, status = agent_files(base, name)
    seconds = item["seconds"]
    pro_seconds = item["at"] + 1 if item["action"] == "restart" else seconds
    pdm = capture_stats(files["pdm"], AGENT_PDM["channels"], AGENT_PDM["width"], seconds, window, AGENT_PDM["rate"])
    pro = capture_stats(files["pro"], AGENT_PRO["channels"], AGENT_PRO["width"], 0.9 * pro_seconds, window, AGENT_PRO["rate"])
    capture = {"pass": "pass3", "source": item["source"], "kind": "agent", "pdm": pdm, "pro": pro, "status": status}
    if item["action"] == "restart":
        capture["pro_b"] = capture_stats(files["pro_b"], AGENT_PRO["channels"], AGENT_PRO["width"], seconds - item["at"] - 1, None, AGENT_PRO["rate"])
        if not capture["pro_b"]["present"]:
            failures.append(f"{name}: no reference capture after the restart")
        elif pro.get("present") and pro["frames"] > 0.8 * seconds * AGENT_PRO["rate"]:
            failures.append(f"{name}: the first reference capture was not cut by the restart")
    for key, spec in (("pdm", AGENT_PDM), ("pro", AGENT_PRO)) + ((("pro_b", AGENT_PRO),) if item["action"] == "restart" else ()):
        values = status.get(key)
        if values is None:
            failures.append(f"{name}: status_{name}_{key}.txt missing")
            continue
        if values.get("format") != spec["format"] or values.get("rate", "").split()[0:1] != [str(spec["rate"])] or values.get("channels") != str(spec["channels"]):
            failures.append(f"{name}: {key} hw_params {values.get('format')} {values.get('rate')} {values.get('channels')} ch, expected {spec['format']} {spec['rate']} {spec['channels']}")
        if stream_start(values) is None:
            failures.append(f"{name}: {key} trigger_time missing")
        try:
            with open(os.path.join(base, f"{'pdm' if key == 'pdm' else 'pro'}_{name}{'_b' if key == 'pro_b' else ''}.err")) as src:
                if "overrun" in src.read():
                    failures.append(f"{name}: {key} arecord reported an overrun")
        except OSError:
            failures.append(f"{name}: {key} arecord log missing")
    return capture


def analyse(args):
    report = {"captures": {}, "failures": []}
    failures = report["failures"]
    noise = {}
    manifest = load_json(args.manifest) or {}
    signals = manifest.get("signals", {})
    entries = []
    for pass_name in ("pass1", "pass2", "pass3"):
        for item in manifest.get("plan", {}).get(pass_name, []):
            entries.append((pass_name, item))
    if not entries:
        failures.append("no plan in the manifest")
    for pass_name, item in entries:
        name, source = item["name"], item["source"]
        base = os.path.join(args.captures, pass_name)
        window = None
        if source != "-":
            level = signals.get(source)
            if level is None:
                failures.append(f"{name}: no level for {source} in the manifest")
            else:
                start = PLAY_DELAY_S + level.get("sound_start_s", 0.0)
                window = (start, start + level["sound_s"])
        if item["kind"] == "agent":
            capture = check_agent_capture(name, item, base, window, failures)
        else:
            pdm = capture_stats(os.path.join(base, f"pdm_{name}.wav"), 8, 4, item["seconds"], window)
            pro = capture_stats(os.path.join(base, f"pro_{name}.wav"), 2, 2, item["seconds"], window)
            capture = {"pass": pass_name, "source": source, "kind": "bench", "pdm": pdm, "pro": pro}
        report["captures"][name] = capture
        pdm, pro = capture["pdm"], capture["pro"]
        for label, stats in (("pdm", pdm), ("pro", pro)):
            if not stats["present"]:
                failures.append(f"{name}: {label} capture missing")
            elif not stats["format_ok"] or not stats["complete"]:
                failures.append(f"{name}: {label} capture wrong format or short")
        if source == "-" and pdm.get("present") and pdm.get("format_ok"):
            noise[name] = {channel: pdm[channel]["band_median_dbfs"] for channel in ("ch2", "ch3")}
    if any(item["action"] != "-" for _, item in entries):
        try:
            with open(os.path.join(args.captures, "pass3.log")) as src:
                log = src.read()
        except OSError:
            log = ""
        for _, item in entries:
            if item["action"] != "-" and f"{item['action']} {item['name']}" not in log:
                failures.append(f"{item['name']}: the {item['action']} is not in pass3.log")
    report["silence_mic_band_dbfs"] = noise
    loudest = {channel: max((levels[channel] for levels in noise.values()), default=-200.0) for channel in ("ch2", "ch3")}
    floors = {"bench": noise.get("silence_a", loudest), "agent": noise.get("agent_silence_a", loudest)}
    for name, capture in report["captures"].items():
        pro, pdm = capture["pro"], capture["pdm"]
        if not (pro.get("present") and pro.get("format_ok") and pdm.get("present") and pdm.get("format_ok")):
            continue
        loops = [pro["ch0"]] + ([capture["pro_b"]["ch0"]] if capture.get("pro_b", {}).get("present") else [])
        for loop in loops:
            if loop["clipped"]:
                failures.append(f"{name}: loopback clipped ({loop['clipped']} samples)")
        for channel in ("ch2", "ch3"):
            if pdm[channel]["clipped"]:
                failures.append(f"{name}: mic {channel} clipped")
        if capture["source"] == "-":
            if loops[0]["band_loudest_dbfs"] > args.silence_loop_max:
                failures.append(f"{name}: loopback {loops[0]['band_loudest_dbfs']} dBFS during silence > {args.silence_loop_max}")
            continue
        loop_peak = max(loop["peak_dbfs"] for loop in loops)
        if not args.loop_min <= loop_peak <= args.loop_max:
            failures.append(f"{name}: loopback peak {loop_peak} dBFS outside {args.loop_min}..{args.loop_max}")
        loop_band = max(loop["band_loudest_dbfs"] for loop in loops)
        if loop_band <= args.silence_loop_max:
            failures.append(f"{name}: loopback {loop_band} dBFS in the sound window not above {args.silence_loop_max}")
        floor = floors[capture["kind"]]
        for channel in ("ch2", "ch3"):
            if pdm[channel]["peak_dbfs"] > args.mic_max:
                failures.append(f"{name}: mic {channel} peak {pdm[channel]['peak_dbfs']} dBFS > {args.mic_max}")
            heard = pdm[channel]["band_loudest_dbfs"]
            if heard < floor[channel] + args.mic_over_noise:
                failures.append(f"{name}: mic {channel} {heard} dBFS in the sound window not {args.mic_over_noise} dB over silence {floor[channel]}")
    with open(args.out, "w") as out:
        json.dump(report, out, indent=2)
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    return 1 if failures else 0


def percentile(values, fraction):
    ordered = sorted(values)
    if not ordered:
        return None
    position = fraction * (len(ordered) - 1)
    low = math.floor(position)
    high = min(low + 1, len(ordered) - 1)
    return ordered[low] + (ordered[high] - ordered[low]) * (position - low)


def power_mean_db(differences):
    if not differences:
        return None
    return -10.0 * math.log10(math.fsum(10 ** (-d / 10.0) for d in differences) / len(differences))


def erle_series(segments, inside, floor, key):
    values = []
    for segment in segments:
        if not inside(segment) or segment[key] is None:
            continue
        if segment["microphone_db"][0] < floor[0] + 15.0:
            continue
        values.append(segment["microphone_db"][0] - segment[key][0])
    return values


def replay_capture(args, base, name, out_dir):
    files, status = agent_files(base, name)
    start = stream_start(status.get("pdm"))
    references = []
    for key in ("pro", "pro_b"):
        if os.path.isfile(files[key]) and stream_start(status.get(key)) is not None and start is not None:
            references += ["--reference", files[key], f"{stream_start(status[key]) - start:.6f}"]
    if not references:
        return None, "no reference stream or trigger_time"
    periods = []
    for key, flag in (("pdm", "--microphone-period"), ("pro", "--reference-period")):
        value = (status.get(key) or {}).get("period_size")
        if value and value.isdigit():
            periods += [flag, value]
    output = os.path.join(out_dir, f"{name}.json")
    command = shlex.split(args.replay) + ["--microphone", files["pdm"]] + references + periods + ["--preset", args.preset, "--output", os.path.join(out_dir, f"{name}.wav"), "--json", output]
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=args.timeout)
    except subprocess.TimeoutExpired:
        return None, f"aec-replay timed out after {args.timeout:.0f} s"
    if result.returncode != 0:
        return None, f"aec-replay exit {result.returncode}: {result.stderr.strip()[-300:]}"
    return load_json(output), None


def envelope_db(values):
    filtered = one_pole_high_pass(values, MATCH_HIGH_PASS_HZ)
    energy = [0.0] + list(itertools.accumulate(v * v for v in filtered))
    hop = int(MATCH_HOP_S * RATE)
    window = int(MATCH_WINDOW_S * RATE)
    return [10.0 * math.log10(max(energy[i + window] - energy[i], 0.0) / window + 1e-20) for i in range(0, len(filtered) - window + 1, hop)]


def pearson(xs, ys):
    count = len(xs)
    mean_x = math.fsum(xs) / count
    mean_y = math.fsum(ys) / count
    sxy = math.fsum((x - mean_x) * (y - mean_y) for x, y in zip(xs, ys))
    sxx = math.fsum((x - mean_x) ** 2 for x in xs)
    syy = math.fsum((y - mean_y) ** 2 for y in ys)
    return sxy / math.sqrt(sxx * syy) if sxx > 0 and syy > 0 else 0.0


def match_play_start(item, base, signals_dir):
    files, status = agent_files(base, item["name"])
    start, reference = stream_start(status.get("pdm")), stream_start(status.get("pro"))
    if start is None or reference is None or not os.path.isfile(files["pro"]):
        return None, "no loopback stream or trigger_time for the play start"
    try:
        channels, width, rate, data = read_wav(os.path.join(signals_dir, item["source"]))
    except (OSError, wave.Error, EOFError) as error:
        return None, f"source {item['source']} not readable: {error}"
    if rate != RATE:
        return None, f"{item['source']} is not {RATE} Hz"
    if width != 2:
        return None, f"{item['source']} is not 16-bit PCM"
    source = envelope_db([v / FULL16 for v in data[0::channels]])
    loopback = envelope_db([v / FULL16 for v in read_raw(files["pro"], AGENT_PRO["width"])[0::AGENT_PRO["channels"]]])
    if item["action"] != "-":
        source = source[:max(int((item["at"] - MATCH_BEFORE_ACTION_S) / MATCH_HOP_S), 0)]
    offset = reference - start
    lags = range(max(round((MATCH_SEARCH_S[0] - offset) / MATCH_HOP_S), 0), round((MATCH_SEARCH_S[1] - offset) / MATCH_HOP_S) + 1)
    if not lags:
        return None, "the loopback starts too late to match the source"
    span = min(len(source), len(loopback) - lags[-1] - round(MATCH_FINE_S / MATCH_HOP_S))
    if span <= 0:
        return None, "the loopback is too short to match the source"
    floor = sorted(loopback)[int(MATCH_NOISE_QUANTILE * (len(loopback) - 1))] + MATCH_NOISE_MARGIN_DB
    gain = master_db(item["master"]) + MATCH_LOOPBACK_DB
    source = [max(v + gain, floor) for v in source[:span]]
    loopback = [max(v, floor) for v in loopback]
    coarse = {lag: pearson(source[::MATCH_COARSE], loopback[lag:lag + span:MATCH_COARSE]) for lag in lags[::MATCH_COARSE]}
    best = max(coarse, key=coarse.get)
    fine = round(MATCH_FINE_S / MATCH_HOP_S)
    refined = {lag: pearson(source, loopback[lag:lag + span]) for lag in range(max(best - fine, 0), best + fine + 1)}
    lag = max(refined, key=refined.get)
    away = [value for other, value in coarse.items() if abs(other - lag) * MATCH_HOP_S > MATCH_AWAY_S]
    correlation = refined[lag]
    margin = correlation - max(away) if away else None
    match = {
        "play_start_s": round(offset + lag * MATCH_HOP_S, 4),
        "correlation": round(correlation, 3),
        "margin": round(margin, 3) if margin is not None else None,
        "span_s": round(span * MATCH_HOP_S, 3),
    }
    if margin is None:
        return match, f"play start not found: no lag more than {MATCH_AWAY_S} s away to compare with"
    if correlation < MATCH_MIN_CORRELATION or margin < MATCH_MIN_MARGIN:
        return match, f"play start not found: correlation {correlation:.4f}, margin {margin:.4f}"
    return match, None


def score_capture(name, item, replay, sections, level, floor, gate, match=None):
    segment_s = replay["segment_s"]
    changes = [change["time_s"] for change in replay["lag_changes"]]
    lock = changes[0] if changes else None
    result = {"lock_s": lock, "lag_changes": replay["lag_changes"], "resyncs_s": replay["resyncs_s"], "block_us_mean": replay["block_us_mean"], "block_us_max": replay["block_us_max"], "failures": []}
    failures = result["failures"]
    silences = []
    result["reference_onset_s"] = replay.get("reference_onset_s")
    play = None
    if match is not None:
        result["play_match"] = match
    if item["source"] == "-":
        silences.append((0.0, math.inf))
    elif match is not None and "play_start_s" in match and not match.get("failed"):
        play = match["play_start_s"]
        silences.append((0.0, play + level.get("sound_start_s", 0.0)))
        for previous, following in zip(sections, sections[1:]):
            silences.append((play + previous["end_s"] + 1.0, play + following["start_s"]))
        result["play_start_s"] = round(play, 3)
    false_locks = [time for time in changes if any(low <= time < high for low, high in silences)]
    result["false_locks_s"] = false_locks
    if false_locks:
        failures.append(f"{name}: lag change in silence at {false_locks}")
    if item["source"] == "-":
        return result
    if play is None:
        if not (match or {}).get("failed"):
            failures.append(f"{name}: no play start, sections not scored")
        return result
    if lock is None:
        failures.append(f"{name}: the delay estimator never locked")
        return result
    after = [segment for segment in replay["segments"] if segment["start_s"] >= lock]
    worst = max((max(o - m for o, m in zip(segment["output_db"], segment["microphone_db"])) for segment in after), default=None)
    result["max_output_over_microphone_db"] = round(worst, 2) if worst is not None else None
    over = [segment["start_s"] for segment in after if any(o - m > gate["amplify_db"] for o, m in zip(segment["output_db"], segment["microphone_db"]))]
    if over:
        failures.append(f"{name}: {len(over)} segments with output more than {gate['amplify_db']} dB above the microphone, first at {over[0]} s")
    result["sections"] = {}
    for section in sections:
        low, high = play + section["start_s"], play + section["end_s"]
        inside = lambda segment, low=low, high=high: segment["start_s"] >= max(low, lock) and segment["start_s"] + segment_s <= high
        output = erle_series(after, inside, floor, "output_db")
        linear = erle_series(after, inside, floor, "linear_db")
        summary = {
            "class": section["class"],
            "segments": len(output),
            "output_erle_mean_db": round(power_mean_db(output), 2) if output else None,
            "output_erle_p10_db": round(percentile(output, 0.1), 2) if output else None,
            "linear_erle_mean_db": round(power_mean_db(linear), 2) if linear else None,
            "linear_erle_p10_db": round(percentile(linear, 0.1), 2) if linear else None,
        }
        result["sections"][section["label"]] = summary
        if section["class"] == "tonal":
            if summary["segments"] < gate["min_segments"]:
                failures.append(f"{name} {section['label']}: only {summary['segments']} scored segments")
            elif summary["linear_erle_p10_db"] is None or summary["linear_erle_p10_db"] < gate["tonal_linear_p10_db"]:
                failures.append(f"{name} {section['label']}: linear ERLE p10 {summary['linear_erle_p10_db']} dB < {gate['tonal_linear_p10_db']}")
        if section["class"] == "speech" and item["master"] == MASTERS[0] and item["action"] == "-":
            if summary["segments"] < gate["min_segments"]:
                failures.append(f"{name} {section['label']}: only {summary['segments']} scored segments")
            else:
                if summary["output_erle_mean_db"] < gate["speech_mean_db"]:
                    failures.append(f"{name} {section['label']}: output ERLE mean {summary['output_erle_mean_db']} dB < {gate['speech_mean_db']}")
                if summary["output_erle_p10_db"] < gate["speech_p10_db"]:
                    failures.append(f"{name} {section['label']}: output ERLE p10 {summary['output_erle_p10_db']} dB < {gate['speech_p10_db']}")
    if item["action"] == "step":
        result["step_s"] = round(play + item["at"], 3)
        for label, low, high in (("before", play + item["at"] - 2.0, play + item["at"]), ("after", play + item["at"], play + item["at"] + 2.0)):
            values = erle_series(after, lambda segment, low=low, high=high: segment["start_s"] >= low and segment["start_s"] + segment_s <= high, floor, "output_db")
            result[f"output_erle_{label}_step_db"] = round(power_mean_db(values), 2) if values else None
    if item["action"] == "restart":
        if not replay["resyncs_s"]:
            failures.append(f"{name}: the restart did not realign the streams")
        else:
            realign = replay["resyncs_s"][0]
            relock = [time for time in changes if time > realign]
            result["relock_s"] = round(relock[0] - realign, 3) if relock else None
            if not relock or relock[0] - realign > gate["relock_s"]:
                values = erle_series(after, lambda segment: segment["start_s"] >= realign + 0.5 and segment["start_s"] + segment_s <= realign + gate["relock_s"], floor, "output_db")
                kept = power_mean_db(values) if values else None
                result["output_erle_after_realign_db"] = round(kept, 2) if kept is not None else None
                if kept is None or kept < gate["speech_p10_db"]:
                    failures.append(f"{name}: no re-lock within {gate['relock_s']} s after the realign at {realign} s (first lag change {result['relock_s']} s later)")
    return result


def agent_score(args):
    manifest = load_json(args.manifest) or {}
    gate = {"amplify_db": args.amplify_db, "tonal_linear_p10_db": args.tonal_linear_p10, "speech_mean_db": args.speech_mean, "speech_p10_db": args.speech_p10, "relock_s": args.relock_s, "min_segments": args.min_segments}
    report = {"preset": args.preset, "gate": gate, "captures": {}, "failures": []}
    failures = report["failures"]
    entries = [item for item in manifest.get("plan", {}).get("pass3", []) if item["kind"] == "agent"]
    if not entries:
        failures.append("no agent pass in the manifest")
    out_dir = os.path.join(os.path.dirname(os.path.abspath(args.out)), "aec")
    os.makedirs(out_dir, exist_ok=True)
    base = os.path.join(args.captures, "pass3")
    replays = {}
    for item in entries:
        replay, error = replay_capture(args, base, item["name"], out_dir)
        if error:
            failures.append(f"{item['name']}: {error}")
        replays[item["name"]] = replay
    matches = {}
    signals_dir = args.signals or os.path.join(os.path.dirname(os.path.abspath(args.manifest)), "stage", "signals")
    for item in entries:
        if item["source"] == "-":
            continue
        match, error = match_play_start(item, base, signals_dir)
        if error:
            failures.append(f"{item['name']}: {error}")
            match = dict(match or {}, failed=error)
        matches[item["name"]] = match
    quiet = replays.get("agent_silence_a")
    floor = None
    if quiet and quiet["segments"]:
        floor = [percentile([segment["microphone_db"][band] for segment in quiet["segments"][2:] or quiet["segments"]], 0.5) for band in range(len(BANDS))]
    else:
        failures.append("agent_silence_a: no microphone floor")
    report["microphone_floor_db"] = [round(value, 2) for value in floor] if floor else None
    for item in entries:
        replay = replays.get(item["name"])
        if replay is None or floor is None:
            continue
        level = manifest["signals"].get(item["source"], {})
        sections = manifest.get("sections", {}).get(item["source"], [])
        result = score_capture(item["name"], item, replay, sections, level, floor, gate, matches.get(item["name"]))
        report["captures"][item["name"]] = result
        failures += result["failures"]
    report["bench_pending"] = "near-end loss at -18 and 0 dB NER: bench double talk on the agent-pass captures, outside the repository"
    report["aec_pass"] = not failures
    with open(args.out, "w") as out:
        json.dump(report, out, indent=2)
    for name, result in report["captures"].items():
        print(f"{name:16s} play {result.get('play_start_s')} s  lock {result.get('lock_s')} s  false locks {len(result.get('false_locks_s', []))}  max out-mic {result.get('max_output_over_microphone_db')} dB  relock {result.get('relock_s', '-')}")
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    print(f"aec_pass={str(not failures).lower()} failures={len(failures)}")
    return 0 if args.no_fail else (1 if failures else 0)


def load_json(path):
    try:
        with open(path) as src:
            return json.load(src)
    except (OSError, ValueError):
        return None


def summary(args):
    manifest = load_json(os.path.join(args.out_dir, "manifest.json"))
    levels = load_json(os.path.join(args.out_dir, "levels.json"))
    aec = load_json(os.path.join(args.out_dir, "aec.json"))
    verified = args.sums_ok.split()
    failures = []
    if args.rc != 0:
        failures.append(f"script exit code {args.rc}")
    for pass_name in ("pass1", "pass2", "pass3"):
        if pass_name not in verified:
            failures.append(f"{pass_name}: checksums not verified")
    for flag, value in (("mixer restored", args.mixer_restored), ("panel /tmp removed", args.tmp_removed), ("lock released", args.lock_released)):
        if value != "true":
            failures.append(f"{flag}: {value}")
    if manifest is None:
        failures.append("manifest.json missing")
    else:
        failures += [f"signals: {f}" for f in manifest["failures"]]
    if levels is None:
        failures.append("levels.json missing")
    else:
        failures += [f"captures: {f}" for f in levels["failures"]]
    result = {
        "issue": 165,
        "started": args.started,
        "finished": args.finished,
        "exit_code": args.rc,
        "master_before": args.master_before,
        "total_sound_s": manifest["total_sound_s"] if manifest else None,
        "max_dac_peak_db": max((s["dac_peak_db"] for s in manifest["signals"].values()), default=None) if manifest else None,
        "variants": bool(manifest and "far_r2m.wav" in manifest["signals"]),
        "checksums_verified": verified,
        "mixer_restored": args.mixer_restored,
        "tmp_removed": args.tmp_removed,
        "lock_released": args.lock_released,
        "silence_mic_band_dbfs": levels.get("silence_mic_band_dbfs") if levels else None,
        "run_pass": not failures,
        "failures": failures,
        "aec_pass": aec["aec_pass"] if aec else None,
        "aec_failures": aec["failures"] if aec else None,
    }
    with open(os.path.join(args.out_dir, "summary.json"), "w") as out:
        json.dump(result, out, indent=2)
    print(f"run_pass={str(not failures).lower()} failures={len(failures)}")
    return 0


def main():
    parser = argparse.ArgumentParser(prog="night-signals.py")
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("generate")
    command.add_argument("dir")
    command.add_argument("--no-tonal", action="store_true")
    command = commands.add_parser("plan")
    command.add_argument("--stage", required=True)
    command.add_argument("--manifest", required=True)
    command.add_argument("--master", type=int, required=True)
    command.add_argument("--variants", action="store_true")
    command.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
    command.add_argument("--silence-s", type=int, default=11)
    command.add_argument("--max-dac-peak", type=float, default=-33.0)
    command.add_argument("--max-dac-rms", type=float, default=-44.0)
    command.add_argument("--max-dac-rms100", type=float, default=-44.0)
    command.add_argument("--max-sound", type=float, default=125.0)
    command = commands.add_parser("analyse")
    command.add_argument("--manifest", required=True)
    command.add_argument("--captures", required=True)
    command.add_argument("--out", required=True)
    command.add_argument("--loop-min", type=float, default=-60.0)
    command.add_argument("--loop-max", type=float, default=-20.0)
    command.add_argument("--silence-loop-max", type=float, default=-70.0)
    command.add_argument("--mic-max", type=float, default=-6.0)
    command.add_argument("--mic-over-noise", type=float, default=10.0)
    command = commands.add_parser("agent-score")
    command.add_argument("--manifest", required=True)
    command.add_argument("--captures", required=True)
    command.add_argument("--out", required=True)
    command.add_argument("--replay", required=True)
    command.add_argument("--signals", default=None)
    command.add_argument("--preset", default="balanced", choices=("balanced", "near", "strong"))
    command.add_argument("--amplify-db", type=float, default=1.0)
    command.add_argument("--tonal-linear-p10", type=float, default=0.0)
    command.add_argument("--speech-mean", type=float, default=20.0)
    command.add_argument("--speech-p10", type=float, default=12.0)
    command.add_argument("--relock-s", type=float, default=1.5)
    command.add_argument("--min-segments", type=int, default=4)
    command.add_argument("--timeout", type=float, default=120.0)
    command.add_argument("--no-fail", action="store_true")
    command = commands.add_parser("summary")
    command.add_argument("--out-dir", required=True)
    command.add_argument("--rc", type=int, required=True)
    command.add_argument("--started", default="")
    command.add_argument("--finished", default="")
    command.add_argument("--master-before", default="")
    command.add_argument("--sums-ok", default="")
    command.add_argument("--mixer-restored", default="unknown")
    command.add_argument("--tmp-removed", default="unknown")
    command.add_argument("--lock-released", default="unknown")
    args = parser.parse_args()
    if args.command == "generate":
        generate(args)
        return 0
    return {"plan": plan, "analyse": analyse, "agent-score": agent_score, "summary": summary}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())

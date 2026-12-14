import argparse
import json
import math
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

RATE = 16000
LOWEST_PARTIAL_HZ = 1500.0
HIGHEST_PARTIAL_HZ = 6500.0
CLEAN_BAND_HZ = 1250.0
ONE_SHOT_FADE_S = 0.004
COMPARE_LIMIT_LSB = 2
THINKING_START_FLOOR_DBFS = -60.0
THINKING_START_LEAD_S = 0.002

C5, E5, G5, A5, C6 = 523.25, 659.26, 783.99, 880.0, 1046.5
E4, G4 = 329.63, 392.0
A6, B6, CS7, E7 = 1760.0, 1975.53, 2217.46, 2637.02
AS6 = 1864.66
B5, D6 = 987.77, 1174.66


def harmonics(fundamental, count, rolloff=0.7, damping=0.28):
    present = [k for k in range(1, 40) if LOWEST_PARTIAL_HZ <= k * fundamental <= HIGHEST_PARTIAL_HZ][:count]
    return [[k, round(rolloff ** index, 4), round(1.0 / (1.0 + damping * index), 4)] for index, k in enumerate(present)]


def bell(*extra):
    partials = [[1, 1.0, 1.0], [2, 0.2, 0.6]]
    partials += [list(item) for item in extra]
    return partials


def tone(start, frequency, partials, attack, tau, gain=1.0):
    kept = [p for p in partials if frequency * p[0] <= 7000.0]
    return {"kind": "tone", "start": start, "frequency": frequency, "partials": kept, "attack": attack, "tau": tau, "gain": gain}


def noise(start, duration, low, high, q, attack, release, seed, gain=1.0, sections=3):
    return {"kind": "noise", "start": start, "duration": duration, "from_hz": low, "to_hz": high, "q": q, "sections": sections, "attack": attack, "release": release, "seed": seed, "gain": gain}


def repeat(events, period, times):
    out = []
    for index in range(times):
        for event in events:
            moved = dict(event)
            moved["start"] = round(event["start"] + index * period, 6)
            out.append(moved)
    return out


def detuned(cents_hz, frequency):
    return [[1, 1.0, 1.0], [1.0 + cents_hz / frequency, 0.6, 1.0], [2, 0.12, 0.6]]


def glass():
    return {
        "wake": {"length": 0.150, "level": ["short", -23.0], "events": [tone(0.0, A6, bell([2.76, 0.12, 0.45]), 0.002, 0.040), tone(0.050, E7, bell(), 0.002, 0.045)]},
        "follow_up": {"length": 0.120, "level": ["short", -26.0], "events": [tone(0.0, B6, bell(), 0.002, 0.025, 0.7), tone(0.035, E7, bell(), 0.002, 0.040)]},
        "thinking": {
            "length": 2.4,
            "level": ["short", -34.0],
            "loop": True,
            "events": [tone(0.02, A6, bell(), 0.012, 0.22), tone(0.82, E7, bell(), 0.012, 0.22, 0.75), tone(1.62, CS7, bell(), 0.012, 0.22, 0.85)],
            "start_events": [],
        },
        "error": {"length": 0.340, "level": ["short", -22.0], "events": [tone(0.0, E7, detuned(7.0, E7), 0.003, 0.070), tone(0.130, AS6, detuned(7.0, AS6), 0.003, 0.090)]},
        "chime": {
            "length": 3.1,
            "level": ["short", -18.0],
            "events": repeat([tone(0.0, E7, bell(), 0.002, 0.25), tone(0.15, CS7, bell(), 0.002, 0.25), tone(0.30, A6, bell(), 0.002, 0.25), tone(0.55, E7, bell(), 0.002, 0.35)], 1.0, 3),
        },
        "tick": {"length": 0.030, "level": ["short", -27.0], "events": [tone(0.0, E7, [[1, 1.0, 1.0]], 0.001, 0.008)]},
    }


def air():
    glint = [[2, 1.0, 1.0], [3, 0.8, 0.8], [4, 0.5, 0.6]]
    soft_glint = [[3, 1.0, 1.0], [4, 0.6, 0.7]]
    low_glint = [[3, 1.0, 1.0], [4, 0.7, 0.8], [5, 0.4, 0.6]]
    return {
        "wake": {"length": 0.150, "level": ["short", -23.0], "events": [noise(0.0, 0.13, 1700.0, 3800.0, 2.2, 0.05, 0.08, 1), tone(0.07, G5, glint, 0.004, 0.030, 0.35)]},
        "follow_up": {"length": 0.120, "level": ["short", -26.0], "events": [noise(0.0, 0.10, 1900.0, 3300.0, 2.2, 0.04, 0.06, 2), tone(0.05, G5, soft_glint, 0.004, 0.025, 0.30)]},
        "thinking": {
            "length": 3.2,
            "level": ["short", -34.0],
            "loop": True,
            "events": [noise(0.0, 1.6, 2200.0, 2200.0, 1.8, 0.7, 0.9, 3), noise(1.6, 1.6, 2700.0, 2700.0, 1.8, 0.7, 0.9, 4, 0.8)],
            "start_events": [tone(0.02, G5, soft_glint, 0.004, 0.030, 0.5)],
        },
        "error": {
            "length": 0.360,
            "level": ["short", -22.0],
            "events": [noise(0.0, 0.20, 3200.0, 1500.0, 2.0, 0.02, 0.15, 5), tone(0.06, E5, low_glint, 0.003, 0.050, 0.5), tone(0.18, C5, low_glint, 0.003, 0.070, 0.5)],
        },
        "chime": {
            "length": 3.1,
            "level": ["short", -18.0],
            "events": repeat([tone(0.0, G5, glint, 0.003, 0.30), tone(0.18, B5, glint, 0.003, 0.30), tone(0.36, D6, [[2, 1.0, 1.0], [3, 0.6, 0.7]], 0.003, 0.40)], 1.0, 3),
        },
        "tick": {"length": 0.020, "level": ["short", -27.0], "events": [noise(0.0, 0.012, 3000.0, 3000.0, 3.0, 0.002, 0.008, 6)]},
    }


def wood():
    def mallet(start, fundamental, tau, gain=1.0, attack=0.0025, count=6):
        return tone(start, fundamental, harmonics(fundamental, count), attack, tau, gain)

    return {
        "wake": {"length": 0.150, "level": ["short", -23.0], "events": [mallet(0.0, C5, 0.045), mallet(0.055, G5, 0.050)]},
        "follow_up": {"length": 0.120, "level": ["short", -26.0], "events": [mallet(0.0, E5, 0.025, 0.6), mallet(0.040, G5, 0.040)]},
        "thinking": {
            "length": 2.8,
            "level": ["short", -34.0],
            "loop": True,
            "events": [mallet(0.02, E5, 0.12, 1.0, 0.006), mallet(0.72, G5, 0.12, 0.8, 0.006), mallet(1.42, E5, 0.12, 0.9, 0.006), mallet(2.12, A5, 0.12, 0.75, 0.006)],
            "start_events": [],
        },
        "error": {"length": 0.360, "level": ["short", -22.0], "events": [mallet(0.0, G4, 0.070), mallet(0.140, E4, 0.100)]},
        "chime": {
            "length": 3.1,
            "level": ["short", -18.0],
            "events": repeat([mallet(0.0, C5, 0.25), mallet(0.15, E5, 0.25), mallet(0.30, G5, 0.25), mallet(0.50, C6, 0.35)], 1.0, 3),
        },
        "tick": {"length": 0.030, "level": ["short", -27.0], "events": [tone(0.0, C6, [[2, 1.0, 1.0], [3, 0.5, 0.7], [4, 0.25, 0.5]], 0.001, 0.008)]},
    }


SETS = {"glass": glass, "air": air, "wood": wood}


def attack_ramp(t, attack):
    ramp = np.ones_like(t)
    if attack > 0:
        inside = t < attack
        ramp[inside] = 0.5 - 0.5 * np.cos(np.pi * t[inside] / attack)
    return ramp


def render_tone(event, total):
    start = int(math.floor(event["start"] * RATE + 0.5))
    longest_tau = max(event["tau"] * p[2] for p in event["partials"])
    length = min(total - start, int(math.ceil((event["attack"] + longest_tau * math.log(1e4)) * RATE)))
    out = np.zeros(total)
    if length <= 0:
        return out
    n = np.arange(length, dtype=np.float64)
    t = n / RATE
    ramp = attack_ramp(t, event["attack"])
    signal = np.zeros(length)
    for ratio, amplitude, decay in event["partials"]:
        frequency = event["frequency"] * ratio
        signal += amplitude * np.sin(2.0 * np.pi * frequency * n / RATE) * np.exp(-t / (event["tau"] * decay))
    out[start:start + length] = event["gain"] * ramp * signal
    return out


def xorshift(state):
    state ^= (state << 13) & 0xFFFFFFFF
    state ^= state >> 17
    state ^= (state << 5) & 0xFFFFFFFF
    return state & 0xFFFFFFFF


def render_noise(event, total):
    start = int(math.floor(event["start"] * RATE + 0.5))
    length = min(total - start, int(math.floor(event["duration"] * RATE + 0.5)))
    out = np.zeros(total)
    state = 0x9E3779B9 ^ (event["seed"] * 0x85EBCA6B & 0xFFFFFFFF)
    history = [[0.0, 0.0, 0.0, 0.0] for _ in range(event["sections"])]
    attack = int(math.floor(event["attack"] * RATE + 0.5))
    release = int(math.floor(event["release"] * RATE + 0.5))
    for index in range(length):
        state = xorshift(state)
        white = state / 4294967296.0 * 2.0 - 1.0
        fraction = index / max(length - 1, 1)
        center = event["from_hz"] * (event["to_hz"] / event["from_hz"]) ** fraction
        w0 = 2.0 * math.pi * center / RATE
        alpha = math.sin(w0) / (2.0 * event["q"])
        a0 = 1.0 + alpha
        cosine = math.cos(w0)
        y = white
        for state_of in history:
            x1, x2, y1, y2 = state_of
            output = (alpha * y - alpha * x2 + 2.0 * cosine * y1 - (1.0 - alpha) * y2) / a0
            state_of[:] = [y, x1, output, y1]
            y = output
        envelope = 1.0
        if index < attack:
            envelope = 0.5 - 0.5 * math.cos(math.pi * index / attack)
        remaining = length - 1 - index
        if remaining < release:
            envelope = min(envelope, 0.5 - 0.5 * math.cos(math.pi * remaining / release))
        out[start + index] = event["gain"] * envelope * y
    return out


def render_events(events, total):
    mix = np.zeros(total)
    for event in events:
        mix += render_tone(event, total) if event["kind"] == "tone" else render_noise(event, total)
    return mix


SHORT_WINDOW = 800
SHORT_STEP = 80


def short_term(signal, circular=False):
    padded = np.concatenate([signal, signal[:SHORT_WINDOW]]) if circular else np.concatenate([signal, np.zeros(max(SHORT_WINDOW - len(signal), 0))])
    squares = np.concatenate([[0.0], np.cumsum(padded ** 2)])
    last = len(padded) - SHORT_WINDOW
    starts = np.arange(0, max(last, 0) + 1, SHORT_STEP)
    return math.sqrt(max((squares[starts + SHORT_WINDOW] - squares[starts]) / SHORT_WINDOW))


def level_gain(signal, level, circular=False):
    kind, target = level
    measured = {"peak": lambda: np.max(np.abs(signal)), "rms": lambda: np.sqrt(np.mean(signal ** 2)), "short": lambda: short_term(signal, circular)}[kind]()
    return 10 ** (target / 20.0) * 32768.0 / measured


def quantize(signal):
    return np.clip(np.floor(signal + 0.5), -32768, 32767).astype(np.int16)


def render_sound(spec):
    length = int(math.floor(spec["length"] * RATE + 0.5))
    if not spec.get("loop"):
        dry = render_events(spec["events"], length)
        fade = int(ONE_SHOT_FADE_S * RATE)
        dry[-fade:] *= 0.5 + 0.5 * np.cos(np.pi * np.arange(fade) / fade)
        return {"sound": quantize(dry * level_gain(dry, spec["level"]))}
    tails = render_events(spec["events"], 2 * length)
    loop = tails[:length] + tails[length:]
    first = tails[:length] + render_events(spec.get("start_events", []), length)
    gain = level_gain(loop, spec["level"], circular=True)
    return {"start": quantize(first * gain), "loop": quantize(loop * gain)}


def legacy():
    def tones(notes):
        out = []
        for frequency, milliseconds in notes:
            count = RATE * milliseconds // 1000
            fade = RATE // 200
            index = np.arange(count)
            envelope = np.minimum(np.minimum(index, count - index) / fade, 1.0)
            value = np.zeros(count) if frequency == 0 else np.sin(2 * np.pi * frequency * index / RATE) * envelope * 0.25 * 32767
            out.append(value.astype(np.int16))
        return np.concatenate(out)

    return {
        "wake": tones([(660, 70), (990, 90)]),
        "error": tones([(440, 120), (330, 200)]),
        "chime": np.tile(tones([(880, 140), (660, 140), (0, 80), (880, 220), (0, 450)]), 3),
        "tick": tones([(1320, 25)]),
    }


def dbfs(value):
    return 20 * math.log10(max(value, 1e-12) / 32768.0)


def describe(samples):
    x = samples.astype(np.float64)
    spectrum = np.abs(np.fft.rfft(x * np.hanning(len(x)))) ** 2
    freqs = np.fft.rfftfreq(len(x), 1 / RATE)
    low = spectrum[freqs < CLEAN_BAND_HZ].sum()
    total = spectrum.sum()
    active = x[np.abs(x) > 10 ** (-50 / 20) * 32768]
    return {
        "seconds": round(len(x) / RATE, 3),
        "peak_dbfs": round(dbfs(np.max(np.abs(x))), 1),
        "rms_dbfs": round(dbfs(np.sqrt(np.mean(x ** 2))), 1),
        "short_dbfs": round(dbfs(short_term(x)), 1),
        "below_1250_db": round(10 * math.log10(max(low, 1e-20) / total), 1),
        "centroid_hz": int((spectrum * freqs).sum() / total),
        "active_rms_dbfs": round(dbfs(np.sqrt(np.mean(active ** 2))), 1) if len(active) else None,
    }


def write(path, samples):
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(path), samples, RATE, subtype="PCM_16")




def silence(seconds):
    return np.zeros(int(round(seconds * RATE)))


def fade_out(signal, seconds):
    out = signal.astype(np.float64).copy()
    fade = int(round(seconds * RATE))
    out[-fade:] *= 0.5 + 0.5 * np.cos(np.pi * np.arange(fade) / fade)
    return out


def thinking_skip(start):
    floor = 10 ** (THINKING_START_FLOOR_DBFS / 20.0) * 32768.0
    audible = np.nonzero(np.abs(start.astype(np.float64)) > floor)[0]
    first = int(audible[0]) if len(audible) else 0
    return max(first - int(round(THINKING_START_LEAD_S * RATE)), 0)


def thinking_preview(rendered, seconds):
    count = int(round(seconds * RATE))
    loops = int(math.ceil(count / len(rendered["loop"]))) + 1
    start = rendered["start"][thinking_skip(rendered["start"]):]
    stream = np.concatenate([start] + [rendered["loop"]] * loops).astype(np.float64)
    return fade_out(stream[:count], 0.025)


def preview(sounds):
    parts = [
        sounds["wake"]["sound"], silence(0.4),
        thinking_preview(sounds["thinking"], 2.0), silence(0.3),
        silence(0.3),
        sounds["follow_up"]["sound"], silence(0.5),
        sounds["error"]["sound"], silence(0.5),
        fade_out(sounds["chime"]["sound"][:RATE], 0.004),
    ]
    return quantize(np.concatenate([np.asarray(part, dtype=np.float64) for part in parts]))


def render_set(recipe):
    return {sound: render_sound(spec) for sound, spec in recipe.items()}


def labelled(sounds):
    rows = {}
    for sound, rendered in sounds.items():
        for part, samples in rendered.items():
            label = sound.replace("_", "-") if part == "sound" else f"{sound}-{part}"
            rows[label] = samples
    return rows


def compare(directory, rendered):
    worst = 0
    for path in sorted(Path(directory).rglob("*.wav")):
        relative = path.relative_to(directory)
        expected = rendered.get((relative.parts[0], path.stem))
        if expected is None:
            print(f"{relative}: no reference")
            worst = max(worst, 1 << 16)
            continue
        actual, _ = sf.read(str(path), dtype="int16")
        same = len(actual) == len(expected)
        difference = int(np.max(np.abs(actual.astype(np.int32) - expected.astype(np.int32)))) if same else 1 << 16
        worst = max(worst, difference)
        print(f"{relative}: max difference {difference} LSB")
    print(f"worst {worst} LSB")
    return worst <= COMPARE_LIMIT_LSB


def main():
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser()
    parser.add_argument("--recipes", default=str(root / "agent" / "src" / "voice" / "sounds.json"))
    parser.add_argument("--wavs", help="write listening copies, previews and report.json here")
    parser.add_argument("--compare", help="directory with WAVs written by the agent's write_wavs test, same layout")
    arguments = parser.parse_args()
    recipes = {name: build() for name, build in SETS.items()}
    if not arguments.compare:
        Path(arguments.recipes).write_text(json.dumps({"rate": RATE, "fade_s": ONE_SHOT_FADE_S, "sets": recipes}, separators=(",", ":")) + "\n")
    rendered = {name: labelled(render_set(recipe)) for name, recipe in recipes.items()}
    rendered["legacy"] = legacy()
    if arguments.wavs:
        out = Path(arguments.wavs)
        report = {}
        for name, rows in rendered.items():
            report[name] = {}
            for label, samples in rows.items():
                write(out / name / f"{label}.wav", samples)
                report[name][label] = describe(samples)
        for name, recipe in recipes.items():
            sounds = render_set(recipe)
            write(out / name / "preview.wav", preview(sounds))
            loop = sounds["thinking"]["loop"].astype(np.float64)
            report[name]["thinking-loop"]["seam_step"] = int(abs(loop[0] - loop[-1]))
            report[name]["thinking-loop"]["max_step"] = int(np.max(np.abs(np.diff(loop))))
        (out / "report.json").write_text(json.dumps(report, indent=1))
        for name, rows in report.items():
            print(name)
            for label, row in rows.items():
                print(f"  {label:16s} {row}")
    if arguments.compare:
        by_name = {(name, label): samples for name, rows in rendered.items() for label, samples in rows.items()}
        if not compare(arguments.compare, by_name):
            sys.exit(1)


if __name__ == "__main__":
    main()

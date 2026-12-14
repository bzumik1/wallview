import argparse
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import voices

RATE = 48000
CHORDS = [(220.0, 277.18, 329.63), (196.0, 246.94, 293.66), (174.61, 220.0, 261.63), (196.0, 246.94, 329.63)]
BEAT = 60 / 110
SECTION_SECONDS = 60


def tone(freq, seconds, harmonics=8):
    t = np.arange(int(seconds * RATE)) / RATE
    x = sum(np.sin(2 * np.pi * freq * k * t) / k for k in range(1, harmonics + 1) if freq * k < 9000)
    return x * np.minimum(1, t / 0.02) * np.exp(-t / (seconds * 0.8))


def add(out, start, piece):
    count = max(0, min(len(piece), len(out) - start))
    out[start:start + count] += piece[:count]


def music(seconds, rng):
    out = np.zeros(int(seconds * RATE))
    snare_filter = signal.butter(2, [1500, 6000], "bandpass", fs=RATE, output="sos")
    hat_filter = signal.butter(2, 7000, "highpass", fs=RATE, output="sos")
    kick_t = np.arange(int(0.15 * RATE)) / RATE
    kick = np.sin(2 * np.pi * (50 + 80 * np.exp(-kick_t * 30)) * kick_t) * np.exp(-kick_t * 20)
    hat_t = np.arange(int(0.05 * RATE)) / RATE
    for i in range(int(seconds / BEAT)):
        start = int(i * BEAT * RATE)
        chord = CHORDS[(i // 4) % 4]
        if i % 2 == 0:
            add(out, start, sum(tone(f, BEAT * 2) for f in chord) * 0.25)
            add(out, start, kick)
        else:
            add(out, start, signal.sosfilt(snare_filter, rng.standard_normal(len(kick_t))) * np.exp(-kick_t * 25) * 2)
        add(out, start, tone(chord[0] / 2, BEAT, 4) * 0.5)
        for half in (0, 0.5):
            hat = signal.sosfilt(hat_filter, rng.standard_normal(len(hat_t))) * np.exp(-hat_t * 80) * 0.6
            add(out, start + int(half * BEAT * RATE), hat)
    return out


def rms(x):
    return np.sqrt(np.mean(x ** 2) + 1e-20)


def render_speech(texts):
    pieces = []
    with tempfile.TemporaryDirectory() as tmp:
        for index, (spec, text) in enumerate(texts):
            path = Path(tmp) / f"s{index}.aiff"
            voices.say(voices.resolve(spec), text, path)
            x, rate = sf.read(path, dtype="float64", always_2d=True)
            pieces.append(signal.resample_poly(x.mean(axis=1), RATE // 50, rate // 50))
    return pieces


def speech_track(pieces, seconds, start_index):
    out = np.zeros(int(seconds * RATE))
    position, i = 0, start_index
    while position < len(out):
        s = pieces[i % len(pieces)]
        s = s / rms(s[np.abs(s) > 0.01 * np.max(np.abs(s))])
        count = min(len(s), len(out) - position)
        out[position:position + count] = s[:count]
        position += len(s) + int(0.6 * RATE)
        i += 1
    return out


def main():
    parser = argparse.ArgumentParser(description="180 s of synthetic music, speech over music and speech alone, for the panel's own media player")
    parser.add_argument("--out", type=Path, default=Path("music"))
    parser.add_argument("--texts", type=Path, default=Path(__file__).with_name("speech-texts.txt"))
    parser.add_argument("--repeat", type=int, default=3, help="also write music-x<N>.wav, the clip N times in a row")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    rng = np.random.default_rng(339)
    pieces = render_speech(voices.read_texts(args.texts))
    m = music(3 * SECTION_SECONDS, rng)
    m /= rms(m)
    n = SECTION_SECONDS * RATE
    sections = [m[:n], m[n:2 * n] * 0.5 + speech_track(pieces, SECTION_SECONDS, 0) * 0.9, speech_track(pieces, SECTION_SECONDS, 3)]
    x = np.concatenate(sections)
    scale = 10 ** (-1 / 20) / np.max(np.abs(x))
    for label, part in zip(("music", "speech+music", "speech"), sections):
        print(label, "rms %.1f dBFS" % (20 * np.log10(rms(part * scale))))
    x *= scale
    sf.write(args.out / "music.wav", x.astype(np.float32), RATE, subtype="PCM_16")
    sf.write(args.out / f"music-x{args.repeat}.wav", np.tile(x, args.repeat).astype(np.float32), RATE, subtype="PCM_16")
    print("seconds", len(x) / RATE, "x", args.repeat)


if __name__ == "__main__":
    main()

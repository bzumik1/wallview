import argparse
import json
import sys
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import room
import voices

RATE = 48000
SPACING = 2.6
LEVEL_GAP = 3.0
CALIBRATION_DIGITAL = -20.0
COMMAND_VOICE = "Zuzana cs_CZ"
COMMANDS = ["Rozsviť světlo v obýváku.", "Kolik je hodin?", "Zhasni všechna světla.", "Nastav časovač na pět minut.",
            "Jaká bude zítra teplota?", "Pusť rádio.", "Vypni televizi.", "Jaké je dnes datum?"]
BABBLE_VOICES = ["Zuzana cs_CZ", "Laura sk_SK", "Daniel en_GB", "Samantha en_US"]


def active_rms_db(x):
    return room.active_rms_db(x, 480, 40)


def load(path):
    x, rate = sf.read(str(path), dtype="float64", always_2d=True)
    x = x.mean(axis=1)
    return signal.resample_poly(x, RATE // 100, rate // 100) if rate != RATE else x


def at(x, digital_db):
    return x * 10 ** ((digital_db - active_rms_db(x)) / 20)


def beep():
    t = np.arange(int(0.25 * RATE)) / RATE
    return 0.1 * np.sin(2 * np.pi * 1500 * t) * np.hanning(len(t))


def say(spec, text):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "speech.aiff"
        voices.say(voices.resolve(spec), text, path)
        return load(path)


def write(out, name, parts, schedule):
    x = np.concatenate(parts)
    peak = np.max(np.abs(x))
    if peak > 0.98:
        sys.exit(f"{name}: peak {peak:.2f} would clip; raise the playback volume and calibrate again")
    out.mkdir(parents=True, exist_ok=True)
    sf.write(out / f"{name}.wav", x.astype(np.float32), RATE, subtype="PCM_16")
    (out / f"{name}.json").write_text(json.dumps({"rate": RATE, "seconds": len(x) / RATE, "peak": float(peak), "events": schedule}, indent=1))
    print(name, round(len(x) / RATE, 1), "s, peak", round(float(peak), 2))


def calibration(out, clip_paths):
    parts, schedule, t = [beep(), np.zeros(RATE)], [], 1.25
    for path in clip_paths[:8]:
        piece = at(load(path), CALIBRATION_DIGITAL)
        schedule.append({"kind": "cal", "clip": path.stem, "start": t, "end": t + len(piece) / RATE, "digital_db": CALIBRATION_DIGITAL})
        parts.append(np.concatenate([piece, np.zeros(int(SPACING * RATE) - len(piece))]))
        t += SPACING
    write(out, "cal", parts, schedule)


def sequence(out, name, clip_paths, distances, gain):
    clips = [load(p) for p in clip_paths]
    parts, schedule, t = [beep(), np.zeros(RATE)], [], 1.25
    for distance in distances:
        digital = room.DISTANCES[distance] - gain
        for path, clip in zip(clip_paths, clips):
            piece = at(clip, digital)
            schedule.append({"kind": "wake", "distance": distance, "clip": path.stem, "start": t, "end": t + len(piece) / RATE})
            parts.append(np.concatenate([piece, np.zeros(int(SPACING * RATE) - len(piece))]))
            t += SPACING
        parts.append(np.zeros(int(LEVEL_GAP * RATE)))
        t += LEVEL_GAP
    write(out, name, parts, schedule)


def commands(out, gain, voice):
    parts, schedule, t = [beep(), np.zeros(RATE)], [], 1.25
    for text in COMMANDS:
        piece = at(say(voice, text), room.DISTANCES["1m"] - gain)
        power = np.convolve(piece ** 2, np.ones(480) / 480, "same")
        active = np.nonzero(power > power.max() * 1e-4)[0]
        schedule.append({"kind": "command", "text": text, "start": t + active[0] / RATE, "end": t + active[-1] / RATE})
        parts += [piece, np.zeros(6 * RATE)]
        t += len(piece) / RATE + 6
    write(out, "commands", parts, schedule)


def babble(out, gain, texts, voice_specs, level_db=-55.0, seconds=420):
    lines = [text for _, text in voices.read_texts(texts)]
    streams = []
    for index, spec in enumerate(voice_specs):
        chosen = lines[index::2] or lines
        speech = np.concatenate([np.concatenate([say(spec, text), np.zeros(int(0.4 * RATE))]) for text in chosen])
        speech = np.tile(speech, int(seconds * RATE / len(speech)) + 1)[: seconds * RATE]
        streams.append(np.roll(at(speech, -20.0), index * 3 * RATE))
    mix = at(sum(streams), level_db - gain)
    write(out, "babble", [beep(), np.zeros(RATE), mix], [{"kind": "babble", "start": 1.25, "end": 1.25 + seconds}])


def bed(out, gain, source, level_db, seconds=440):
    speech = load(source)
    speech = np.tile(speech, int(seconds * RATE / len(speech)) + 1)[: seconds * RATE]
    write(out, "bed", [beep(), np.zeros(RATE), at(speech, level_db - gain)], [{"kind": "bed", "start": 1.25, "end": 1.25 + seconds}])


def main():
    parser = argparse.ArgumentParser(description="Calibration signal (no --gain) or the test signals for a calibrated talker")
    parser.add_argument("--clips", type=Path, default=Path("clips"), help="wake phrase clips p_*.wav, see make-wake-clips.py")
    parser.add_argument("--out", type=Path, default=Path("signals"))
    parser.add_argument("--texts", type=Path, default=Path(__file__).with_name("speech-texts.txt"))
    parser.add_argument("--command-voice", default=COMMAND_VOICE, help="'Name locale' of the macOS voice that says the commands")
    parser.add_argument("--babble-voices", nargs="+", default=BABBLE_VOICES, metavar="'Name locale'", help="macOS voices of the babble, one per speaker")
    parser.add_argument("--gain", type=float, help="microphone dB minus digital dB, from calib.py")
    parser.add_argument("--bed", type=Path, help="audio to loop as a TV-like background (bed.wav), set to --bed-level at the microphone")
    parser.add_argument("--bed-level", type=float, default=-50.5, help="active RMS of the bed at the microphone in dBFS")
    args = parser.parse_args()
    clip_paths = sorted(args.clips.glob("p_*.wav"))
    if not clip_paths:
        sys.exit(f"no p_*.wav in {args.clips}")
    if args.gain is None:
        calibration(args.out, clip_paths)
        return
    sequence(args.out, "seq_music", clip_paths, ["0.3m", "1m", "3m"], args.gain)
    sequence(args.out, "seq_full", clip_paths, ["0.3m", "1m", "3m", "5m"], args.gain)
    sequence(args.out, "seq_noise", clip_paths, ["1m", "3m", "5m"], args.gain)
    commands(args.out, args.gain, args.command_voice)
    babble(args.out, args.gain, args.texts, args.babble_voices)
    if args.bed:
        bed(args.out, args.gain, args.bed, args.bed_level)


if __name__ == "__main__":
    main()

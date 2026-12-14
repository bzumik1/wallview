import argparse
import json
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import calib
import room

BANDS = [(200, 500), (500, 1000), (1000, 2000), (2000, 4000), (4000, 6000)]


def band_levels(x):
    return [10 * np.log10(np.mean(room.bandpass(x, lo, hi) ** 2) + 1e-20) for lo, hi in BANDS]


def main():
    parser = argparse.ArgumentParser(description="How dull the talker is: each band's level relative to 200-500 Hz, at the microphone against the played clip")
    parser.add_argument("recording", type=Path, help="NAME.pdm.raw of the calibration signal")
    parser.add_argument("schedule", type=Path, help="JSON schedule written by make-signals.py")
    parser.add_argument("--wav", type=Path, help="the played WAV, default: the schedule's name with .wav")
    args = parser.parse_args()

    x = room.mic(args.recording)
    schedule = json.loads(args.schedule.read_text())
    onset = calib.beep_onset(x)
    played, rate = sf.read(args.wav or args.schedule.with_suffix(".wav"))
    played = signal.resample_poly(played, 1, rate // room.RATE)
    heard, source = [], []
    for e in schedule["events"]:
        a, b = int((onset + e["start"]) * room.RATE), int((onset + e["end"]) * room.RATE)
        heard.append(band_levels(x[a:b]))
        source.append(band_levels(played[int(e["start"] * room.RATE): int(e["end"] * room.RATE)]))
    heard, source = np.median(heard, axis=0), np.median(source, axis=0)
    gap = x[int(0.3 * room.RATE): int((onset - 0.2) * room.RATE)]
    floor = band_levels(gap)
    print(json.dumps({
        "bands_hz": [f"{lo}-{hi}" for lo, hi in BANDS],
        "heard_vs_source_rel_200_500_db": [round(float((h - heard[0]) - (s - source[0])), 1) for h, s in zip(heard, source)],
        "heard_dbfs": [round(float(v), 1) for v in heard],
        "mic_floor_dbfs_before_beep": [round(float(v), 1) for v in floor],
    }))


if __name__ == "__main__":
    main()

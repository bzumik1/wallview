import argparse
import json
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import room


def beep_onset(x):
    t = np.arange(int(0.25 * room.RATE)) / room.RATE
    ref = np.sin(2 * np.pi * 1500 * t) * np.hanning(len(t))
    corr = np.abs(signal.fftconvolve(x[: 20 * room.RATE], ref[::-1], "valid"))
    return int(np.argmax(corr)) / room.RATE


def window_levels(x, schedule, shift):
    levels = []
    for e in schedule["events"]:
        a = int((shift + e["start"] - 0.05) * room.RATE)
        b = int((shift + e["end"] + 0.05) * room.RATE)
        levels.append(room.active_rms_db(x[a:b], 160, 30))
    return levels


def main():
    parser = argparse.ArgumentParser(description="Talker gain: microphone dB minus digital dB, from a recording of the calibration signal")
    parser.add_argument("recording", type=Path, help="NAME.pdm.raw of the calibration signal")
    parser.add_argument("schedule", type=Path, help="JSON schedule written by make-signals.py")
    parser.add_argument("--wav", type=Path, help="the played WAV, default: the schedule's name with .wav")
    args = parser.parse_args()

    x = room.rbj_high_pass(room.mic(args.recording))
    schedule = json.loads(args.schedule.read_text())
    onset = beep_onset(x)
    levels = window_levels(x, schedule, onset)
    floor = 10 * np.log10(np.mean(x[int(0.3 * room.RATE): int((onset - 0.2) * room.RATE)] ** 2) + 1e-30)

    played, rate = sf.read(args.wav or args.schedule.with_suffix(".wav"))
    played = room.rbj_high_pass(signal.resample_poly(played, 1, rate // room.RATE))
    reference = window_levels(played, schedule, 0.0)
    gain = float(np.median(np.array(levels) - np.array(reference)))
    print(json.dumps({"beep_s": round(onset, 3), "clip_levels": [round(v, 1) for v in levels], "floor_dbfs": round(float(floor), 1), "gain_db": round(gain, 1)}))


if __name__ == "__main__":
    main()

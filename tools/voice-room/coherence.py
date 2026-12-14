import argparse
import json

import numpy as np
from scipy import signal

import room

BANDS = [(300, 1000), (1000, 2000), (2000, 4000), (4000, 7000)]


def coherence(a, b):
    f, c = signal.coherence(a, b, fs=room.RATE, nperseg=1024)
    return float(np.mean(c[(f >= 300) & (f <= 4000)])), c, f


def search(mic, ref, at, length, deltas):
    window = mic[at * room.RATE:(at + length) * room.RATE]
    best = None
    for d in deltas:
        start = at * room.RATE + d
        if start < 0:
            continue
        value, c, f = coherence(window, ref[start:start + length * room.RATE])
        if best is None or value > best[0]:
            best = (value, d, c, f)
    return best


def main():
    parser = argparse.ArgumentParser(description="Offset between the microphone and the codec loopback by coherence, and the linear canceller's ERLE bound per band")
    room.add_paths(parser, signals=False, out=False)
    parser.add_argument("blocks", nargs="+", help="blocks recorded with --pro while music played")
    parser.add_argument("--at", type=int, default=8, help="start of the analysed window in seconds")
    parser.add_argument("--length", type=int, default=4, help="length of the window in seconds")
    args = parser.parse_args()

    for name in args.blocks:
        mic = room.mic(args.rec / f"{name}.pdm.raw")
        ref = room.loopback(args.rec / f"{name}.pro.raw")
        coarse = search(mic, ref, args.at, args.length, range(-3 * room.RATE, 3 * room.RATE, 160))
        fine = search(mic, ref, args.at, args.length, range(coarse[1] - 200, coarse[1] + 201, 4))
        value, d, c, f = fine
        erle = [round(float(10 * np.log10(1 / (1 - np.mean(c[(f >= lo) & (f < hi)])))), 1) for lo, hi in BANDS]
        print(json.dumps({"block": name, "coherence_300_4000": round(value, 2), "reference_offset_s": round(d / room.RATE, 4),
                          "max_linear_erle_db": dict(zip(["300-1k", "1-2k", "2-4k", "4-7k"], erle))}))


if __name__ == "__main__":
    main()

import argparse
import json

import numpy as np

import room


def main():
    parser = argparse.ArgumentParser(description="Speech level, noise level just before each phrase and the speech-to-noise ratio in 200-4000 Hz, per distance")
    room.add_paths(parser, out=False)
    parser.add_argument("blocks", nargs="+")
    args = parser.parse_args()
    for name in args.blocks:
        x = room.mic(args.rec / f"{name}.pdm.raw")
        wake, _ = room.wake_events(args.rec, args.signals, name, x)
        y = room.bandpass(x, 200, 4000)
        by = {}
        for e in wake:
            a, b = int(e["start"] * room.RATE), int(e["end"] * room.RATE)
            speech = 10 * np.log10(np.mean(y[a:b] ** 2) + 1e-20)
            noise = 10 * np.log10(np.mean(y[a - int(0.9 * room.RATE): a - int(0.1 * room.RATE)] ** 2) + 1e-20)
            excess = 10 * np.log10(max(10 ** (speech / 10) - 10 ** (noise / 10), 1e-20)) - noise
            by.setdefault(e["distance"], []).append((speech, noise, excess))
        print(json.dumps({"block": name, "per_distance_median_speech_noise_snr_db": {
            d: [round(float(np.median([row[i] for row in rows])), 1) for i in range(3)] for d, rows in by.items()}}))


if __name__ == "__main__":
    main()

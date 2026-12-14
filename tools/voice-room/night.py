import argparse
import json
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import room

DECIMATION = 3


def sliding_levels(path):
    data, _ = sf.read(path, dtype="int32", always_2d=True)
    x = data[:, 2:4].astype(np.float64).mean(axis=1) / 65536.0
    y = room.rbj_high_pass(signal.resample_poly(x, 1, DECIMATION))[room.RATE // 4:]
    blocks = len(y) // 512
    power = (y[: blocks * 512].reshape(-1, 512) ** 2).mean(axis=1)
    return 10 * np.log10(np.convolve(power, np.ones(32) / 32, "valid") / 32768.0 ** 2)


def main():
    parser = argparse.ArgumentParser(description="Sound level of silence captures of the PDM card (WAV, 48 kHz, microphones on channels 2 and 3), sliding 1.024 s windows decimated to 16 kHz")
    parser.add_argument("captures", nargs="+", type=Path)
    args = parser.parse_args()
    levels = np.concatenate([sliding_levels(path) for path in args.captures])
    p50, p95, p99 = np.percentile(levels, [50, 95, 99])
    print(json.dumps({"windows": len(levels), "p50": round(float(p50), 1), "p95": round(float(p95), 1), "p99": round(float(p99), 1), "max": round(float(levels.max()), 1)}))


if __name__ == "__main__":
    main()

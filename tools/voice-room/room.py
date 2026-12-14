import argparse
import json
import os
import shlex
import subprocess
import sys
from collections import deque
from pathlib import Path

import numpy as np
from scipy import signal

RATE = 16000
CEILING = 10 ** (-1 / 20)
LOOKAHEAD = round(0.005 * RATE)
RELEASE = np.exp(-1 / (0.1 * RATE))
TAIL = 1.5
DISTANCES = {"0.3m": -48.0, "1m": -58.0, "3m": -68.0, "5m": -74.0}


def add_paths(parser, rec=True, signals=True, models=False, out=True):
    if rec:
        parser.add_argument("--rec", type=Path, default=Path("rec"), help="recordings: NAME.pdm.raw, NAME.pro.raw, NAME.t0, NAME.play")
    if signals:
        parser.add_argument("--signals", type=Path, default=Path("signals"), help="played WAV files with their JSON schedules")
    if models:
        parser.add_argument("--models", type=Path, default=Path("models"), help="wake word manifests, see make-cutoffs.py")
    if out:
        parser.add_argument("--out", type=Path, default=Path("score"), help="where results are written")


def command_from_env(variable):
    value = os.environ.get(variable)
    if not value:
        sys.exit(f"{variable} must hold the command that runs the tool, for example: {variable}='limactl shell VM -- /path/to/tool'")
    return shlex.split(value)


def cutoff_manifest(cutoff):
    if float(cutoff) == 0.85:
        return "okay_nabu.json"
    return f"okay_nabu_{round(float(cutoff) * 100):03d}.json"


def mic(path):
    raw = np.fromfile(path, dtype="<i4")
    raw = raw[: len(raw) // 4 * 4].reshape(-1, 4)
    return raw[:, 2:4].astype(np.float64).mean(axis=1) / 65536.0 / 32768.0


def loopback(path):
    pro = np.fromfile(path, dtype="<i2").reshape(-1, 2)
    return signal.resample_poly(pro[:, 0] / 32768, 1, 3)


def rbj_high_pass(x, hz=100.0):
    w = 2 * np.pi * hz / RATE
    c, a = np.cos(w), np.sin(w) / (2 * 2 ** -0.5)
    b = np.array([(1 + c) / 2, -(1 + c), (1 + c) / 2])
    d = np.array([1 + a, -2 * c, 1 - a])
    return signal.lfilter(b / d[0], d / d[0], x)


def high_pass(x):
    return signal.sosfilt(signal.butter(4, 120, "highpass", fs=RATE, output="sos"), x)


def bandpass(x, low, high):
    return signal.sosfilt(signal.butter(4, [low, high], "bandpass", fs=RATE, output="sos"), x)


def band_db(x, low=200, high=4000):
    return float(10 * np.log10(np.mean(bandpass(x, low, high) ** 2) + 1e-20))


def active_rms_db(x, frame, range_db):
    frames = x[: len(x) // frame * frame].reshape(-1, frame)
    power = np.mean(frames ** 2, axis=1)
    keep = power > power.max() * 10 ** (-range_db / 10)
    return float(10 * np.log10(np.mean(power[keep])))


def limiter(x):
    if np.max(np.abs(x)) <= CEILING:
        return np.concatenate([np.zeros(LOOKAHEAD), x[:-LOOKAHEAD]])
    out = np.empty_like(x)
    delay = deque([0.0] * LOOKAHEAD)
    minimums = deque()
    window = deque([1.0] * (LOOKAHEAD + 1))
    window_sum = float(LOOKAHEAD + 1)
    smoothed = 1.0
    for index, value in enumerate(x):
        need = 1.0 if abs(value) <= CEILING else CEILING / abs(value)
        while minimums and minimums[-1][1] >= need:
            minimums.pop()
        minimums.append((index, need))
        while minimums[0][0] + LOOKAHEAD + 1 <= index:
            minimums.popleft()
        low = minimums[0][1]
        smoothed = low if low < smoothed else low + RELEASE * (smoothed - low)
        window_sum += smoothed - window.popleft()
        window.append(smoothed)
        delay.append(value)
        out[index] = min(max(delay.popleft() * (window_sum / len(window)), -CEILING), CEILING)
    return out


def wake_chain(x, gain_db):
    return limiter(high_pass(x) * 10 ** (gain_db / 20))


def write_s16(path, y):
    np.clip(np.round(y * 32768), -32768, 32767).astype("<i2").tofile(path)


def find_beeps(x, expected):
    t = np.arange(int(0.25 * RATE)) / RATE
    ref = np.sin(2 * np.pi * 1500 * t) * np.hanning(len(t))
    found = []
    for e in expected:
        a = max(0, int((e - 3) * RATE))
        b = min(len(x), int((e + 3) * RATE))
        corr = np.abs(signal.fftconvolve(x[a:b], ref[::-1], "valid"))
        found.append((a + int(np.argmax(corr))) / RATE)
    return found


def events(rec, signals, name, x):
    t0 = float((rec / f"{name}.t0").read_text().split()[0])
    lines = (rec / f"{name}.play").read_text().split("\n")
    plays = [(float(lines[i]), lines[i + 1]) for i in range(0, len(lines) - 1, 2)]
    onsets = find_beeps(x, [p[0] - t0 + 0.6 for p in plays])
    out = []
    for onset, (_, wav) in zip(onsets, plays):
        schedule = json.loads((signals / Path(wav).with_suffix(".json").name).read_text())
        for e in schedule["events"]:
            out.append(dict(e, start=e["start"] + onset, end=e["end"] + onset, file=wav))
    return out, onsets


def wake_events(rec, signals, name, x=None):
    if x is None:
        x = mic(rec / f"{name}.pdm.raw")
    evs, onsets = events(rec, signals, name, x)
    return [e for e in evs if e["kind"] == "wake"], onsets


def replay(command, path, manifest):
    run = subprocess.run([*command, "--model", str(Path(manifest).resolve()), str(Path(path).resolve())], capture_output=True, text=True, check=True)
    return [d["seconds"] for d in json.loads(run.stdout)["detections"]]


def match(seconds, wake):
    hit, false = set(), []
    for s in seconds:
        found = [i for i, e in enumerate(wake) if e["start"] <= s <= e["end"] + TAIL]
        if found:
            hit.add(found[0])
        else:
            false.append(round(s, 1))
    return hit, false


def per_distance(wake, hit):
    per = {}
    for i, e in enumerate(wake):
        counts = per.setdefault(e["distance"], [0, 0])
        counts[1] += 1
        counts[0] += i in hit
    return per


def score_stream(command, models, cutoff, y, wake, scratch):
    write_s16(scratch, y)
    seconds = replay(command, scratch, models / cutoff_manifest(cutoff))
    hit, false = match(seconds, wake)
    return per_distance(wake, hit), false


def level_series(x):
    y = rbj_high_pass(x)[RATE // 4:]
    blocks = len(y) // 512
    ms = (y[: blocks * 512].reshape(-1, 512) ** 2).mean(axis=1)
    windows = ms[: blocks // 32 * 32].reshape(-1, 32).mean(axis=1)
    return 10 * np.log10(windows)


def level_stats(levels):
    p50, p95, p99 = np.percentile(levels, [50, 95, 99])
    return {"windows": len(levels), "p50": round(float(p50), 1), "p95": round(float(p95), 1), "p99": round(float(p99), 1),
            "max": round(float(levels.max()), 1), "ge_-60": int((np.round(levels) >= -60).sum())}

import argparse
import array
import hashlib
import json
import math
import os
import random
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


def generate(args):
    os.makedirs(args.dir, exist_ok=True)
    rng = random.Random(SEED)
    write_wav(os.path.join(args.dir, "sweep.wav"), log_sweep())
    write_wav(os.path.join(args.dir, "pink_lo.wav"), pink_bursts(rng, -24.0))
    write_wav(os.path.join(args.dir, "pink_hi.wav"), pink_bursts(rng, -14.0))
    write_wav(os.path.join(args.dir, "far_off.wav"), speech_shaped(rng))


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
    return {
        "duration_s": round(len(left) / RATE, 3),
        "sound_s": round(span, 3),
        "peak_dbfs": round(db(peak), 2),
        "active_rms_dbfs": round(db(active_rms), 2),
    }


def plan_entries(variants):
    pass1 = [("silence_a", "-"), ("sweep_1", "sweep.wav"), ("pinklo_1", "pink_lo.wav"), ("pinkhi_1", "pink_hi.wav"), ("far_off_1", "far_off.wav")]
    if variants:
        pass1 += [("far_cur_1", "far_cur.wav"), ("far_r2m_1", "far_r2m.wav")]
    pass2 = [("sweep_2", "sweep.wav"), ("pinklo_2", "pink_lo.wav"), ("pinkhi_2", "pink_hi.wav"), ("far_off_2", "far_off.wav"), ("silence_b", "-")]
    return {"pass1": pass1, "pass2": pass2}


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as src:
        for chunk in iter(lambda: src.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def plan(args):
    signals = os.path.join(args.stage, "signals")
    levels = {name: file_levels(os.path.join(signals, name)) for name in sorted(os.listdir(signals)) if name.endswith(".wav")}
    gain = master_db(args.master)
    failures = []
    for name, level in levels.items():
        dac_peak = level["peak_dbfs"] + gain
        dac_rms = level["active_rms_dbfs"] + gain
        level["dac_peak_db"] = round(dac_peak, 2)
        level["dac_rms_db"] = round(dac_rms, 2)
        if dac_peak > args.max_dac_peak:
            failures.append(f"{name}: DAC peak {dac_peak:.1f} dB > {args.max_dac_peak}")
        if dac_rms > args.max_dac_rms:
            failures.append(f"{name}: DAC active RMS {dac_rms:.1f} dB > {args.max_dac_rms}")
    passes = plan_entries(args.variants)
    total_sound = 0.0
    for pass_name, entries in passes.items():
        lines = []
        for name, source in entries:
            if source == "-":
                seconds = args.silence_s
            else:
                if source not in levels:
                    failures.append(f"{pass_name}: missing {source}")
                    continue
                total_sound += levels[source]["sound_s"]
                seconds = math.ceil(levels[source]["duration_s"]) + CAPTURE_MARGIN_S
            lines.append(f"{name} {source} {args.master} {seconds}\n")
        with open(os.path.join(args.stage, f"{pass_name}.txt"), "w") as out:
            out.writelines(lines)
    if total_sound > args.max_sound:
        failures.append(f"total sound {total_sound:.1f} s > {args.max_sound} s")
    with open(os.path.join(args.stage, "signals.sha256"), "w") as out:
        for name in levels:
            out.write(f"{sha256(os.path.join(signals, name))}  signals/{name}\n")
    manifest = {
        "master": args.master,
        "master_db": gain,
        "limits": {"dac_peak_db": args.max_dac_peak, "dac_rms_db": args.max_dac_rms, "sound_s": args.max_sound},
        "total_sound_s": round(total_sound, 2),
        "signals": levels,
        "plan": {p: [list(e) for e in entries] for p, entries in passes.items()},
        "failures": failures,
    }
    with open(args.manifest, "w") as out:
        json.dump(manifest, out, indent=2)
    for name, level in levels.items():
        print(f"{name:12s} {level['duration_s']:6.2f} s  peak {level['peak_dbfs']:6.1f} dBFS  rms {level['active_rms_dbfs']:6.1f} dBFS  DAC peak {level['dac_peak_db']:6.1f} dB")
    print(f"total sound {total_sound:.1f} s")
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


def window_rms_dbfs(data, channels, channel, full, start_s, end_s):
    first = int(start_s * RATE)
    last = int(end_s * RATE)
    values = data[first * channels + channel:last * channels:channels]
    if not values:
        return -200.0
    return round(db(math.sqrt(math.fsum(float(v) * v for v in values) / len(values)) / full), 2)


def capture_stats(path, expected_channels, expected_width, seconds, window=None):
    if not os.path.isfile(path):
        return {"present": False}
    channels, width, rate, data = read_wav(path)
    frames = len(data) // channels
    full = FULL16 if width == 2 else FULL32
    skip = int(PDM_SKIP_S * rate)
    result = {
        "present": True,
        "format_ok": channels == expected_channels and width == expected_width and rate == RATE,
        "frames": frames,
        "complete": frames >= 0.95 * seconds * RATE,
    }
    picks = (0,) if expected_channels == 2 else (2, 3)
    for channel in picks:
        result[f"ch{channel}"] = channel_stats(data, channels, channel, full, skip)
        if window:
            result[f"ch{channel}"]["active_rms_dbfs"] = window_rms_dbfs(data, channels, channel, full, window[0], window[1])
    return result


def analyse(args):
    report = {"captures": {}, "failures": []}
    failures = report["failures"]
    noise = {}
    entries = []
    manifest = load_json(args.manifest) or {}
    signal_sound_s = {name: level["sound_s"] for name, level in manifest.get("signals", {}).items()}
    for pass_name in ("pass1", "pass2"):
        with open(os.path.join(args.stage, f"{pass_name}.txt")) as src:
            for line in src:
                name, source, master, seconds = line.split()
                entries.append((pass_name, name, source, int(seconds)))
    for pass_name, name, source, seconds in entries:
        base = os.path.join(args.captures, pass_name)
        window = None
        if source != "-":
            sound_s = signal_sound_s.get(source)
            if sound_s is None:
                failures.append(f"{name}: no sound length for {source} in the manifest")
            else:
                window = (PLAY_DELAY_S, PLAY_DELAY_S + sound_s)
        pdm = capture_stats(os.path.join(base, f"pdm_{name}.wav"), 8, 4, seconds, window)
        pro = capture_stats(os.path.join(base, f"pro_{name}.wav"), 2, 2, seconds)
        report["captures"][name] = {"pass": pass_name, "source": source, "pdm": pdm, "pro": pro}
        for label, stats in (("pdm", pdm), ("pro", pro)):
            if not stats["present"]:
                failures.append(f"{name}: {label} capture missing")
            elif not stats["format_ok"] or not stats["complete"]:
                failures.append(f"{name}: {label} capture wrong format or short")
        if source == "-" and pdm.get("present") and pdm.get("format_ok"):
            noise[name] = max(pdm["ch2"]["rms_dbfs"], pdm["ch3"]["rms_dbfs"])
    report["silence_mic_rms_dbfs"] = noise
    floor = noise.get("silence_a", max(noise.values()) if noise else -200.0)
    for name, capture in report["captures"].items():
        pro, pdm = capture["pro"], capture["pdm"]
        if not (pro.get("present") and pro.get("format_ok") and pdm.get("present") and pdm.get("format_ok")):
            continue
        loop = pro["ch0"]
        if loop["clipped"]:
            failures.append(f"{name}: loopback clipped ({loop['clipped']} samples)")
        for channel in ("ch2", "ch3"):
            if pdm[channel]["clipped"]:
                failures.append(f"{name}: mic {channel} clipped")
        if capture["source"] == "-":
            if loop["peak_dbfs"] > args.silence_loop_max:
                failures.append(f"{name}: loopback peak {loop['peak_dbfs']} dBFS during silence")
            continue
        if not args.loop_min <= loop["peak_dbfs"] <= args.loop_max:
            failures.append(f"{name}: loopback peak {loop['peak_dbfs']} dBFS outside {args.loop_min}..{args.loop_max}")
        for channel in ("ch2", "ch3"):
            if pdm[channel]["peak_dbfs"] > args.mic_max:
                failures.append(f"{name}: mic {channel} peak {pdm[channel]['peak_dbfs']} dBFS > {args.mic_max}")
            active = pdm[channel].get("active_rms_dbfs")
            if active is None or active < floor + args.mic_over_noise:
                failures.append(f"{name}: mic {channel} RMS {active} dBFS over the sound window not {args.mic_over_noise} dB over silence")
    with open(args.out, "w") as out:
        json.dump(report, out, indent=2)
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    return 1 if failures else 0


def load_json(path):
    try:
        with open(path) as src:
            return json.load(src)
    except (OSError, ValueError):
        return None


def summary(args):
    manifest = load_json(os.path.join(args.out_dir, "manifest.json"))
    levels = load_json(os.path.join(args.out_dir, "levels.json"))
    verified = args.sums_ok.split()
    failures = []
    if args.rc != 0:
        failures.append(f"script exit code {args.rc}")
    for pass_name in ("pass1", "pass2"):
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
        "silence_mic_rms_dbfs": levels["silence_mic_rms_dbfs"] if levels else None,
        "run_pass": not failures,
        "failures": failures,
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
    command = commands.add_parser("plan")
    command.add_argument("--stage", required=True)
    command.add_argument("--manifest", required=True)
    command.add_argument("--master", type=int, required=True)
    command.add_argument("--variants", action="store_true")
    command.add_argument("--silence-s", type=int, default=11)
    command.add_argument("--max-dac-peak", type=float, default=-33.0)
    command.add_argument("--max-dac-rms", type=float, default=-44.0)
    command.add_argument("--max-sound", type=float, default=90.0)
    command = commands.add_parser("analyse")
    command.add_argument("--stage", required=True)
    command.add_argument("--manifest", required=True)
    command.add_argument("--captures", required=True)
    command.add_argument("--out", required=True)
    command.add_argument("--loop-min", type=float, default=-60.0)
    command.add_argument("--loop-max", type=float, default=-20.0)
    command.add_argument("--silence-loop-max", type=float, default=-50.0)
    command.add_argument("--mic-max", type=float, default=-6.0)
    command.add_argument("--mic-over-noise", type=float, default=10.0)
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
    return {"plan": plan, "analyse": analyse, "summary": summary}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())

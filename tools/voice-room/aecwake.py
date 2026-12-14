import argparse
import json
import subprocess
import sys

import numpy as np
from scipy.io import wavfile

import room

SETTLE = room.RATE // 4


def run_canceller(command, args, name, start, stem):
    mic_path = (args.rec / f"{name}.pdm.raw").resolve()
    pro_path = (args.rec / f"{name}.pro.raw").resolve()
    call = [*command, "--microphone", str(mic_path), "--reference", str(pro_path), str(start), "--preset", args.preset,
            "--output", f"{stem}.wav", "--json", f"{stem}.json"]
    if "linear" in args.streams:
        call += ["--linear", f"{stem}.f32"]
    run = subprocess.run(call, capture_output=True, text=True)
    if run.returncode != 0:
        hint = "\nthe linear stream needs an aec-replay built with a --linear option (a local patch, not upstream); use --streams raw output without it" if "linear" in args.streams else ""
        sys.exit(f"aec-replay failed for {name}:\n{run.stderr.strip()}{hint}")


def streams_of(args, name, stem):
    raw = room.mic(args.rec / f"{name}.pdm.raw")
    info = json.loads(open(f"{stem}.json").read())
    streams = {"raw": raw}
    if "linear" in args.streams:
        streams["linear"] = np.concatenate([np.zeros(SETTLE), np.fromfile(f"{stem}.f32", "<f4").astype(float)])
    if "output" in args.streams:
        _, samples = wavfile.read(f"{stem}.wav")
        streams["output"] = np.concatenate([np.zeros(SETTLE), samples[info["output_offset_samples"]:].astype(float) / 32768])
    return info, {label: streams[label] for label in args.streams}


def main():
    parser = argparse.ArgumentParser(description="Wake word hits on the raw microphone, the canceller's linear output and its full output, for blocks recorded with --pro")
    room.add_paths(parser, models=True)
    parser.add_argument("--blocks", nargs="+", required=True, metavar="NAME:LOOPBACK_START_S", help="block and the loopback start offset in seconds, from coherence.py")
    parser.add_argument("--preset", default="balanced", choices=["balanced", "near", "strong"])
    parser.add_argument("--cutoffs", nargs="+", default=["0.69", "0.56", "0.50"])
    parser.add_argument("--streams", nargs="+", default=["raw", "linear", "output"], choices=["raw", "linear", "output"])
    parser.add_argument("--gain", type=int, default=24)
    parser.add_argument("--reuse", action="store_true", help="score the canceller output already in --out instead of running it again")
    args = parser.parse_args()
    wake_command = room.command_from_env("WAKE_REPLAY")
    aec_command = None if args.reuse else room.command_from_env("AEC_REPLAY")
    args.out.mkdir(parents=True, exist_ok=True)

    for block in args.blocks:
        name, start = block.split(":")
        stem = str((args.out / f"aec_{name}_{args.preset}").resolve())
        if not args.reuse:
            run_canceller(aec_command, args, name, float(start), stem)
        info, streams = streams_of(args, name, stem)
        wake, _ = room.wake_events(args.rec, args.signals, name, streams["raw"])
        row = {"block": name, "preset": args.preset, "lag_changes": info["lag_changes"][:3], "resyncs": len(info["resyncs_s"]),
               "music_only_band_dbfs": {label: round(room.band_db(y[2 * room.RATE: 27 * room.RATE]), 1) for label, y in streams.items()}}
        scratch = args.out / f"aecwake_{name}.stream.raw"
        for label, y in streams.items():
            chain = room.wake_chain(y, args.gain)
            for cutoff in args.cutoffs:
                per, false = room.score_stream(wake_command, args.models, cutoff, chain, wake, scratch)
                row[f"{label}_{cutoff}"] = {k: v[0] for k, v in per.items()} | {"false": len(false)}
        scratch.unlink()
        print(json.dumps(row), flush=True)


if __name__ == "__main__":
    main()

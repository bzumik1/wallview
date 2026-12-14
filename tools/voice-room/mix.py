import argparse
import json

import numpy as np

import room

DEFAULT_NOISES = ["music220=b1:1:28", "music240=b2:1:28", "tvlike=b4:3:58", "babble=b5:3:30"]
DEFAULT_OFFSETS = [-30, -20, -15, -10, -5, 0]


def parse_noise(text):
    label, spec = text.split("=")
    block, start, end = spec.split(":")
    return label, block, int(start), int(end)


def main():
    parser = argparse.ArgumentParser(description="Offline mix: the clean block's wake phrases plus the noise of another block at scaled levels, scored with wake-replay")
    room.add_paths(parser, models=True)
    parser.add_argument("--clean", default="b3", help="block with the wake phrases and no noise")
    parser.add_argument("--noise", nargs="+", default=DEFAULT_NOISES, metavar="LABEL=BLOCK:START_S:END_S", help="a noise-only stretch of a recorded block")
    parser.add_argument("--offsets", type=int, nargs="+", default=DEFAULT_OFFSETS, help="noise level in dB relative to the recording")
    parser.add_argument("--cutoffs", nargs="+", default=["0.69", "0.56"])
    parser.add_argument("--gain", type=int, default=24)
    args = parser.parse_args()
    command = room.command_from_env("WAKE_REPLAY")

    clean = room.mic(args.rec / f"{args.clean}.pdm.raw")
    wake, _ = room.wake_events(args.rec, args.signals, args.clean, clean)
    rows = []
    args.out.mkdir(parents=True, exist_ok=True)
    scratch = args.out / "mix.stream.raw"
    for label, block, start, end in map(parse_noise, args.noise):
        noise = room.mic(args.rec / f"{block}.pdm.raw")[start * room.RATE: end * room.RATE]
        noise = noise - noise.mean()
        base = room.band_db(noise)
        tiled = np.tile(noise, len(clean) // len(noise) + 1)[: len(clean)]
        for offset in args.offsets:
            y = room.wake_chain(clean + tiled * 10 ** (offset / 20), args.gain)
            row = {"noise": label, "offset_db": offset, "noise_band_dbfs": round(base + offset, 1)}
            for cutoff in args.cutoffs:
                per, false = room.score_stream(command, args.models, cutoff, y, wake, scratch)
                row[cutoff] = {k: v[0] for k, v in per.items()}
                row[cutoff + "_false"] = len(false)
            rows.append(row)
            print(json.dumps(row), flush=True)
    scratch.unlink()
    (args.out / "mix.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))


if __name__ == "__main__":
    main()

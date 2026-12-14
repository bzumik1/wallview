import argparse
import json

import numpy as np

import room


def mask_events(x, rec, signals, name):
    wake, _ = room.wake_events(rec, signals, name, x)
    quiet = np.ones(len(x), bool)
    for e in wake:
        quiet[max(0, int((e["start"] - 0.3) * room.RATE)): int((e["end"] + 0.5) * room.RATE)] = False
    return x[quiet]


def phrase_levels(x, wake, threshold):
    levels = room.level_series(x)
    starts = (room.RATE // 4 + np.arange(len(levels)) * 16384) / room.RATE
    by = {}
    for e in wake:
        touching = (starts < e["end"] + 0.3) & (starts + 1.024 > e["start"] - 0.3)
        by.setdefault(e["distance"], []).append(levels[touching].max())
    return {d: {"median_of_max": round(float(np.median(v)), 1), "min": round(float(min(v)), 1), "max": round(float(max(v)), 1),
                "share_at_or_above_threshold": round(float(np.mean(np.round(v) >= threshold)), 2)} for d, v in by.items()}


def main():
    parser = argparse.ArgumentParser(description="The panel's Sound level of a recording: 1.024 s windows, 100 Hz high-pass, mean of both microphones, dBFS")
    room.add_paths(parser, out=False)
    parser.add_argument("block", help="NAME of NAME.pdm.raw in --rec")
    parser.add_argument("--start", type=float, default=0.0, help="first second to use")
    parser.add_argument("--end", type=float, help="last second to use")
    parser.add_argument("--between-clips", action="store_true", help="drop the wake phrases of the block's schedule and 0.3 s before and 0.5 s after each, needs the block's .t0 and .play")
    parser.add_argument("--phrases", action="store_true", help="instead: the highest window touching each wake phrase of the block, per distance")
    parser.add_argument("--threshold", type=float, default=-60, help="Sound threshold for --phrases")
    parser.add_argument("--thresholds", type=float, nargs="*", default=[-66, -64, -62, -60], help="also count windows at or above these levels")
    args = parser.parse_args()

    x = room.mic(args.rec / f"{args.block}.pdm.raw")
    if args.phrases:
        wake, _ = room.wake_events(args.rec, args.signals, args.block, x)
        print(json.dumps(phrase_levels(x, wake, args.threshold)))
        return
    if args.between_clips:
        x = mask_events(x, args.rec, args.signals, args.block)
    x = x[int(args.start * room.RATE): None if args.end is None else int(args.end * room.RATE)]
    levels = room.level_series(x)
    result = room.level_stats(levels)
    result["count_ge"] = {str(t): int((np.round(levels) >= t).sum()) for t in args.thresholds}
    print(json.dumps(result))


if __name__ == "__main__":
    main()

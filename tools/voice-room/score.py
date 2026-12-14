import argparse
import json

import room


def score_block(args, command, name):
    x = room.mic(args.rec / f"{name}.pdm.raw")
    wake, onsets = room.wake_events(args.rec, args.signals, name, x)
    result = {"block": name, "seconds": round(len(x) / room.RATE, 1), "beeps": [round(o, 2) for o in onsets], "rows": {}}
    filtered = room.high_pass(x)
    scratch = args.out / f"{name}.stream.raw"
    for gain in args.gains:
        y = room.limiter(filtered * 10 ** (gain / 20))
        for cutoff in args.cutoffs:
            per, false = room.score_stream(command, args.models, cutoff, y, wake, scratch)
            result["rows"][f"g{gain}_c{cutoff}"] = {"hits": {k: f"{v[0]}/{v[1]}" for k, v in per.items()}, "false": false}
    scratch.unlink()
    return result


def main():
    parser = argparse.ArgumentParser(description="Wake word hits per distance and false wakes of recorded blocks, through the agent's wake chain and wake-replay")
    parser.add_argument("blocks", nargs="+", help="block names, files NAME.pdm.raw in --rec")
    room.add_paths(parser, models=True)
    parser.add_argument("--gains", type=int, nargs="+", default=[12, 24], help="digital gain in dB before the limiter")
    parser.add_argument("--cutoffs", nargs="+", default=["0.85", "0.69", "0.56", "0.50", "0.40"])
    args = parser.parse_args()
    command = room.command_from_env("WAKE_REPLAY")
    args.out.mkdir(parents=True, exist_ok=True)
    for name in args.blocks:
        result = score_block(args, command, name)
        print(json.dumps(result))
        (args.out / f"{name}.json").write_text(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()

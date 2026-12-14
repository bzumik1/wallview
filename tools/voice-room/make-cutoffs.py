import argparse
import json
from pathlib import Path

import room


def main():
    parser = argparse.ArgumentParser(description="Copies of the okay_nabu manifest with another probability_cutoff, next to the model")
    parser.add_argument("--models", type=Path, default=Path("models"), help="directory with okay_nabu.json and okay_nabu.tflite, see tools/voice/fetch-wake-words.sh")
    parser.add_argument("cutoffs", nargs="*", default=["0.69", "0.56", "0.50", "0.40", "0.30", "0.20", "0.10"])
    args = parser.parse_args()
    manifest = json.loads((args.models / "okay_nabu.json").read_text())
    for cutoff in args.cutoffs:
        manifest["micro"]["probability_cutoff"] = float(cutoff)
        path = args.models / room.cutoff_manifest(cutoff)
        path.write_text(json.dumps(manifest, indent=2) + "\n")
        print(path)


if __name__ == "__main__":
    main()

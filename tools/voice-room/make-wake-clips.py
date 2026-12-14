import argparse
import subprocess
from pathlib import Path

import voices

RATES = {"r0": None, "r150": 150}


def main():
    parser = argparse.ArgumentParser(description="Render the wake phrase with macOS voices at the default rate and at 150 words per minute")
    parser.add_argument("--out", type=Path, default=Path("clips"))
    parser.add_argument("--voices", type=Path, default=Path(__file__).with_name("wake-voices.txt"), help="one 'Name locale' per line")
    parser.add_argument("--phrase", default="Okay Nabu")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    for spec in args.voices.read_text().split("\n"):
        if not spec.strip():
            continue
        name, locale = spec.split()
        voice = voices.resolve(spec)
        stem = f"p_{name}_{locale}"
        for suffix, rate in RATES.items():
            command = ["say", "-v", voice, "--file-format=WAVE", "--data-format=LEI16@16000", "-o", str(args.out / f"{stem}_{suffix}.wav")]
            if rate:
                command += ["-r", str(rate)]
            subprocess.run([*command, args.phrase], check=True)
    print(len(list(args.out.glob("p_*.wav"))), "clips in", args.out)


if __name__ == "__main__":
    main()

import argparse
import cmath
import gzip
import math
import subprocess
import sys
from collections import Counter
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
DEFAULT_REV = "origin/claude/project-thread-3bjdnn"
CAPTURE_DIR = "tools/perf/captures/touchfw-sweep-2026-11-29/captures"


def read_capture(name, rev):
    path = Path(name)
    if path.is_file():
        raw = path.read_bytes()
    else:
        local = REPO / CAPTURE_DIR / f"{name}.txt.gz"
        if local.is_file():
            raw = local.read_bytes()
        else:
            spec = f"{rev}:{CAPTURE_DIR}/{name}.txt.gz"
            run = subprocess.run(["git", "-C", str(REPO), "show", spec], capture_output=True)
            if run.returncode != 0:
                raise SystemExit(f"{name}: not a file, not in {CAPTURE_DIR}, and git show {spec} failed")
            raw = run.stdout
    text = gzip.decompress(raw).decode() if raw[:2] == b"\x1f\x8b" else raw.decode()
    rises = []
    for line in text.splitlines():
        fields = line.split()
        if fields and fields[0] == "R":
            rises.append(int(fields[1]))
    return [(b - a) / 1e6 for a, b in zip(rises, rises[1:])]


def coherence(values, q):
    z = sum(cmath.exp(2j * math.pi * v / q) for v in values) / max(1, len(values))
    return abs(z), (cmath.phase(z) / (2 * math.pi) * q) % q


def classes(name, rr, q, period):
    limit = period + 2.5 * q
    after_overrun, after_timer = [], []
    for prev, cur in zip(rr, rr[1:]):
        if cur > limit:
            continue
        (after_overrun if prev > limit else after_timer).append(cur)
    for label, values in (("after an overrun", after_overrun), ("after a timer-paced frame", after_timer)):
        c, phase = coherence(values, q)
        _, phase_t = coherence([v - period for v in values], q)
        print(f"{name}: {label}: n {len(values)}, coherence {c:.3f}, phase {phase:.3f} ms mod q, "
              f"phase of (interval - T) {phase_t:.3f} ms mod q")


def pairs(rr, q, period, total):
    limit = period + 2.5 * q
    for p, a, b in zip(rr, rr[1:], rr[2:]):
        if p > limit or a > limit or b > limit:
            continue
        total[(round((a - period) / q), round((b - period) / q))] += 1


def main():
    p = argparse.ArgumentParser(description="split INT R-to-R intervals of touchprobe captures into the timer-paced "
                                            "comb T + k q and the back-to-back comb, and count (k1, k2) pairs")
    p.add_argument("--q", type=float, default=0.771, help="conversion time in ms")
    p.add_argument("--period", type=float, default=9.08, help="touched frame period T in ms")
    p.add_argument("--rev", default=DEFAULT_REV, help="git revision that holds the captures")
    p.add_argument("captures", nargs="+", help="capture file paths, or names under " + CAPTURE_DIR)
    args = p.parse_args()
    total = Counter()
    for name in args.captures:
        rr = read_capture(name, args.rev)
        classes(name, rr, args.q, args.period)
        pairs(rr, args.q, args.period, total)
    n = sum(total.values())
    print(f"consecutive timer-paced pairs: {n}")
    for key, count in total.most_common(8):
        print(f"  (k1, k2) = {key}: {count} ({100 * count / max(1, n):.1f} %)")
    zero = sum(v for k, v in total.items() if k[0] + k[1] == 0)
    print(f"k1 + k2 = 0: {zero} of {n} ({100 * zero / max(1, n):.1f} %)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

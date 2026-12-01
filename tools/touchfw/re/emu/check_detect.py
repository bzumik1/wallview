import math
import random
import struct
import sys

import detect_model as model
from emucommon import CB_DIV, CB_EDGE, CB_MOD, CFG_BASE, call, load_images, new_cpu, parse_args, write8, write32

DETECT_CORE = 0xAE7C
RAW = 0x20000668
COMP = 0x200007D0
FLAGS = 0x20000AB0
CAND_COUNT = 0x20000A1F
QUIET = 0x20000A1D
DETECT_THR = 0x20000A1A
NOISE_MASK12 = 0x20000AD0
TAB_Y = 0x20000A98
TAB_X = 0x20000A9C
CANDIDATES = 0x2000091A
CAND_PEAKS = 0x2000090E


def patched(flash, patch):
    image = bytearray(flash)
    for off, val in patch.items():
        image[CFG_BASE + off] = val
    return image


def run_rom(flash, rom, m, comp, det_thr, mask12, edge_slot, rows, cols):
    mu = new_cpu(flash, rom, peripherals=True)
    write32(mu, CB_DIV, 0x045D)
    write32(mu, CB_MOD, 0x0465)
    write32(mu, CB_EDGE, 0x0AA9 if edge_slot else 0)
    write32(mu, TAB_Y, 0x1804)
    write32(mu, TAB_X, 0x1824)
    write32(mu, NOISE_MASK12, mask12)
    write8(mu, DETECT_THR, det_thr)
    for r in range(rows):
        for c in range(cols):
            mu.mem_write(RAW + 2 * (r * cols + c), struct.pack("<h", m[r][c]))
            write8(mu, COMP + r * cols + c, comp[r][c])
    call(mu, DETECT_CORE, (0, 0), 0x20000FF0, 5_000_000)

    def rd(a, n):
        return bytes(mu.mem_read(a, n))

    out = {
        "flags": rd(FLAGS, 1)[0] & 4,
        "cand_count": rd(CAND_COUNT, 1)[0],
        "quiet": rd(QUIET, 1)[0],
        "comp": [[rd(COMP + r * cols + c, 1)[0] for c in range(cols)] for r in range(rows)],
        "cands": {},
        "peaks": {},
    }
    for i in range(out["cand_count"]):
        out["cands"][i] = struct.unpack("<HHH", rd(CANDIDATES + 6 * i, 6))
        out["peaks"][i] = tuple(rd(CAND_PEAKS + 2 * i, 2))
    return out


def run_model(flash, m, comp, det_thr, mask12, edge_slot):
    cfg = model.Cfg(flash)
    st = model.State()
    cm = [row[:] for row in comp]
    model.detect_core(m, cm, det_thr, mask12, cfg, st, edge_slot)
    return {
        "flags": st.flags & 4,
        "cand_count": st.cand_count,
        "quiet": st.quiet,
        "comp": cm,
        "cands": {i: st.cands[i] for i in range(st.cand_count)},
        "peaks": {i: st.peaks[i] for i in range(st.cand_count)},
    }


def make_map(rng, rows, cols):
    m = [[int(rng.gauss(0, rng.choice([2, 5, 10]))) for _ in range(cols)] for _ in range(rows)]
    for _ in range(rng.choice([0, 1, 1, 2, 2, 3, 4])):
        cy, cx = rng.uniform(-0.5, rows - 0.5), rng.uniform(-0.5, cols - 0.5)
        amp = rng.choice([rng.uniform(15, 60), rng.uniform(40, 200), rng.uniform(100, 600)])
        sg = rng.choice([rng.uniform(0.35, 0.8), rng.uniform(0.6, 1.4), rng.uniform(1.2, 3.0)])
        for r in range(rows):
            for c in range(cols):
                m[r][c] += int(amp * math.exp(-((r - cy) ** 2 + (c - cx) ** 2) / (2 * sg * sg)))
    if rng.random() < 0.15:
        r, c = rng.randrange(rows), rng.randrange(cols)
        m[r][c] = rng.randint(-300, 600)
    return [[max(-32768, min(32767, v)) for v in row] for row in m]


def main():
    args = parse_args("compare ROM detect_core 0xae7c (with centroid 0xa344) against detect_model.py", 2000)
    base, rom = load_images(args)
    rng = random.Random(args.seed)
    bad = 0
    stats = {"cands": 0, "p0": 0, "p1": 0, "p2": 0, "reject": 0, "c0": 0, "c80": 0}
    for case in range(args.cases):
        patch = {
            0x01: rng.choice([12, 12, 24, 37, 48, 64, 127]),
            0x1A: rng.choice([100, 100, 30, 10, 0]),
            0x9B: rng.choice([1, 1, 1, 2]),
            0x18: rng.choice([10, 10, 3, 0]),
            0x19: rng.choice([30, 30, 12]),
        }
        flash = patched(base, patch)
        rows, cols = flash[CFG_BASE + 6], flash[CFG_BASE + 5]
        m = make_map(rng, rows, cols)
        comp = [[rng.randrange(64) for _ in range(cols)] for _ in range(rows)]
        if rng.random() < 0.2:
            for _ in range(rng.randint(1, 6)):
                comp[rng.randrange(rows)][rng.randrange(cols)] |= rng.choice([0x40, 0x80, 0xC0])
        det_thr = rng.choice([37, 40, 46, 60])
        mask12 = rng.choice([0, 0, 0, 1])
        edge_slot = rng.choice([True, True, False])
        a = run_rom(flash, rom, m, comp, det_thr, mask12, edge_slot, rows, cols)
        b = run_model(flash, m, comp, det_thr, mask12, edge_slot)
        stats["cands"] += a["cand_count"]
        stats["p0" if mask12 else ("p2" if patch[0x9B] == 2 else "p1")] += 1
        stats["reject"] += a["flags"] == 0 and a["quiet"] != 0
        stats["c0"] += sum(1 for i in a["cands"] if a["cands"][i][0] < 32 and a["cands"][i][1] < 32)
        stats["c80"] += sum(1 for row in a["comp"] for v in row if (v & 0xC0) == 0x80)
        if a != b:
            bad += 1
            if bad <= 5:
                print("MISMATCH case", case, patch, "det_thr", det_thr, "mask12", mask12, "edge", edge_slot)
                print(" map", m)
                print(" comp_in", comp)
                for k in a:
                    if a[k] != b[k]:
                        print(" ", k, "rom", a[k], "model", b[k])
    print("cases", args.cases, "mismatches", bad, stats)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

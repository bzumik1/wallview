import random
import struct
import sys

import detect_model as model
from emucommon import CB_DIV, CFG_BASE, call, load_images, new_cpu, parse_args, write8, write32

TRK_COST = 0x9CB4
SLOT_RECORDS = 0x2000093E
CANDIDATES = 0x2000091A
CAND_COUNT = 0x20000A1F
COST = 0x20000674
K_OUT = 0x20000F80
S2C = 0x20000668


def model_cost(slots, cands, size):
    s2c = [i for i in range(size) if slots[i][0] != 0x0F]
    k = len(s2c)
    n = len(cands)
    cost = [0] * (size * size)
    if k == 0:
        return 0, k, s2c, None
    if k == 1 and n == 1:
        return 1, k, s2c, None
    dx = dy = 0
    if k == n:
        mcx = model.idiv(sum(c[0] for c in cands), n)
        mcy = model.idiv(sum(c[1] for c in cands), n)
        msx = model.idiv(sum(slots[i][1] for i in s2c), k)
        msy = model.idiv(sum(slots[i][2] for i in s2c), k)
        dx, dy = mcx - msx, mcy - msy
    for a, i in enumerate(s2c):
        for j in range(n):
            ex = abs(slots[i][1] + dx - cands[j][0]) & 0xFFFF
            ey = abs(slots[i][2] + dy - cands[j][1])
            cost[a * size + j] = (ex + ey) & 0xFFFF
    return (k if k > n else n), k, s2c, cost


def main():
    args = parse_args("compare ROM trk_cost 0x9cb4 against its transcription", 5000)
    flash, rom = load_images(args)
    rng = random.Random(args.seed)
    size = flash[CFG_BASE + 0x0B]
    bad = 0
    for _ in range(args.cases):
        slots = []
        for i in range(size):
            sid = i if rng.random() < 0.5 else 0x0F
            slots.append((sid, rng.randint(-20, 500), rng.randint(-20, 500)))
        n = rng.randint(1, size)
        cands = [(rng.randint(0, 480), rng.randint(0, 480)) for _ in range(n)]
        mu = new_cpu(flash, rom)
        write32(mu, CB_DIV, 0x045D)
        write8(mu, CAND_COUNT, n)
        for i, (sid, x, y) in enumerate(slots):
            write8(mu, SLOT_RECORDS + 36 * i, sid)
            mu.mem_write(SLOT_RECORDS + 36 * i + 0x18, struct.pack("<hh", x, y))
        for j, (x, y) in enumerate(cands):
            mu.mem_write(CANDIDATES + 6 * j, struct.pack("<HH", x, y))
        mu.mem_write(COST, b"\xaa" * (2 * size * size))
        ret = call(mu, TRK_COST, (COST, K_OUT, S2C), 0x20000F00, 1_000_000)
        k = mu.mem_read(K_OUT, 1)[0]
        s2c = list(mu.mem_read(S2C, k))
        cost = list(struct.unpack("<%dH" % (size * size), bytes(mu.mem_read(COST, 2 * size * size))))
        mret, mk, ms2c, mcost = model_cost(slots, cands, size)
        if not (ret == mret and k == mk and s2c == ms2c and (mcost is None or cost == mcost)):
            bad += 1
            if bad < 4:
                print("MISMATCH", slots, cands, (ret, k, s2c, cost), (mret, mk, ms2c, mcost))
    print("cases", args.cases, "mismatches", bad)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

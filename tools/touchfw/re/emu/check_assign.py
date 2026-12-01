import itertools
import random
import struct
import sys

from emucommon import CB_DIV, CB_MOD, CFG_BASE, call, load_images, new_cpu, parse_args, write8, write32

TRK_ASSIGN = 0x9AD0
CAND_COUNT = 0x20000A1F
COST = 0x20000674
C2S = 0x2000066E


def brute(cost, size, k, n):
    best = None
    if n <= k:
        for perm in itertools.permutations(range(k), n):
            t = sum(cost[perm[j] * size + j] for j in range(n))
            if best is None or t < best[0]:
                best = (t, list(perm))
    else:
        for perm in itertools.permutations(range(n), k):
            t = sum(cost[a * size + perm[a]] for a in range(k))
            if best is None or t < best[0]:
                m = [0xFF] * n
                for a in range(k):
                    m[perm[a]] = a
                best = (t, m)
    return best


def main():
    args = parse_args("check that ROM trk_assign 0x9ad0 returns a minimum-cost assignment", 3000)
    flash, rom = load_images(args)
    rng = random.Random(args.seed)
    size = flash[CFG_BASE + 0x0B]
    bad_total = other_tie = skipped = 0
    for _ in range(args.cases):
        k = rng.randint(1, size)
        n = rng.randint(1, size)
        if k == 1 and n == 1:
            skipped += 1
            continue
        hi = rng.choice([30, 1000, 60000])
        cost = [0] * (size * size)
        for a in range(k):
            for j in range(n):
                cost[a * size + j] = rng.randint(0, hi)
        mu = new_cpu(flash, rom)
        write32(mu, CB_DIV, 0x045D)
        write32(mu, CB_MOD, 0x0465)
        write8(mu, CAND_COUNT, n)
        mu.mem_write(COST, struct.pack("<%dH" % (size * size), *cost))
        call(mu, TRK_ASSIGN, (COST, C2S, k, n), 0x20000F00, 20_000_000)
        c2s = list(mu.mem_read(C2S, n))
        t = sum(cost[c2s[j] * size + j] for j in range(n) if c2s[j] != 0xFF)
        used = [x for x in c2s if x != 0xFF]
        valid = len(used) == len(set(used)) == min(k, n) and all(x < k for x in used)
        bt, bm = brute(cost, size, k, n)
        if not valid or t != bt:
            bad_total += 1
            if bad_total < 4:
                print("NOT MINIMAL", k, n, cost, c2s, t, bt, bm)
        elif c2s != bm:
            other_tie += 1
    print("cases", args.cases, "skipped (k = n = 1)", skipped, "not minimal or invalid", bad_total,
          "minimal but another tie choice than the first-found exhaustive search", other_tie)
    return 1 if bad_total else 0


if __name__ == "__main__":
    sys.exit(main())

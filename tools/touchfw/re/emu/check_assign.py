import itertools
import random
import struct
import sys

from emucommon import CB_DIV, CB_MOD, CFG_BASE, call, load_images, new_cpu, parse_args, write8, write32

TRK_ASSIGN = 0x9AD0
CAND_COUNT = 0x20000A1F
COST = 0x20000674
C2S = 0x2000066E


def trk_assign(cost, size, k, n):
    c2s = [0xFF] * size
    pairs, larger = (n, k) if n <= k else (k, n)
    total = found = slot_used = cand_used = s_best = 0
    j_best = size
    while found < pairs:
        for a in range(k):
            if slot_used >> a & 1:
                continue
            row_min = 0xFFFF
            for j in range(n):
                if not cand_used >> j & 1 and cost[a * size + j] < row_min:
                    row_min = cost[a * size + j]
                    j_best = j
            col_min = 0xFFFF
            for b in range(k):
                if not slot_used >> b & 1 and cost[b * size + j_best] <= col_min:
                    col_min = cost[b * size + j_best]
                    s_best = b
            if s_best == a:
                total += col_min
                found += 1
                c2s[j_best] = a
                cand_used |= 1 << j_best
                slot_used |= 1 << a
            if found == pairs:
                break
    best = total
    sel = [0] * size
    depth = acc = used = 0
    while True:
        s = sel[depth]
        while used >> s & 1:
            s += 1
        if s >= larger:
            if depth == 0:
                break
            depth -= 1
            s = sel[depth]
        else:
            acc += cost[s * size + depth]
            used |= 1 << s
            sel[depth] = s
            if acc < best:
                if depth + 1 >= n:
                    best = acc
                    c2s = sel[:]
                else:
                    depth += 1
                    sel[depth] = 0
                    continue
        acc -= cost[s * size + depth]
        used &= ~(1 << s)
        sel[depth] += 1
    return [0xFF if c >= k or i >= n else c for i, c in enumerate(c2s)]


def brute_total(cost, size, k, n):
    if n <= k:
        return min(sum(cost[p[j] * size + j] for j in range(n)) for p in itertools.permutations(range(k), n))
    return min(sum(cost[a * size + p[a]] for a in range(k)) for p in itertools.permutations(range(n), k))


def main():
    args = parse_args("compare ROM trk_assign 0x9ad0 with its transcription (algorithms 12.2), ties included", 10000)
    flash, rom = load_images(args)
    rng = random.Random(args.seed)
    size = flash[CFG_BASE + 0x0B]
    mismatch = not_minimal = tie_cases = 0
    for _ in range(args.cases):
        k = rng.randint(1, size)
        n = rng.randint(1, size)
        hi = rng.choice([0, 1, 2, 3, 30, 1000, 60000, 0xFFFE])
        tie_cases += hi <= 3
        cost = [0] * (size * size)
        for a in range(k):
            for j in range(n):
                cost[a * size + j] = rng.randint(0, hi)
        mu = new_cpu(flash, rom)
        write32(mu, CB_DIV, 0x045D)
        write32(mu, CB_MOD, 0x0465)
        write8(mu, CAND_COUNT, n)
        mu.mem_write(COST, struct.pack("<%dH" % (size * size), *cost))
        mu.mem_write(C2S, b"\x55" * size)
        call(mu, TRK_ASSIGN, (COST, C2S, k, n), 0x20000F00, 20_000_000)
        rom_c2s = list(mu.mem_read(C2S, size))
        model = trk_assign(cost, size, k, n)
        if rom_c2s != model:
            mismatch += 1
            if mismatch < 4:
                print("MISMATCH", k, n, cost, "rom", rom_c2s, "model", model)
        total = sum(cost[rom_c2s[j] * size + j] for j in range(n) if rom_c2s[j] != 0xFF)
        if total != brute_total(cost, size, k, n):
            not_minimal += 1
    print("cases", args.cases, "with many ties", tie_cases, "mismatches against the transcription", mismatch,
          "not minimal", not_minimal)
    return 1 if mismatch or not_minimal else 0


if __name__ == "__main__":
    sys.exit(main())

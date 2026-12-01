import struct

DC = [1, 1, 0, -1]
DR = [0, 1, 1, 1]


def s8(v):
    v &= 0xff
    return v - 256 if v & 0x80 else v


def s16(v):
    v &= 0xffff
    return v - 0x10000 if v & 0x8000 else v


def s32(v):
    v &= 0xffffffff
    return v - 0x100000000 if v & 0x80000000 else v


def idiv(a, b):
    a, b = s32(a), s32(b)
    if b == 0:
        return 0
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b >= 0) else -q


class Cfg:
    def __init__(self, flash):
        self.b = flash[0x1604:0x1604 + 0x200]
        self.flash = flash

    def __getitem__(self, i):
        return self.b[i]

    def s8(self, i):
        return s8(self.b[i])

    def u16(self, i):
        return struct.unpack_from('<H', self.b, i)[0]

    def u32(self, i):
        return struct.unpack_from('<I', self.b, i)[0]


def edge_flash(cfg, axis, peak, inner, row, col):
    if axis:
        off = cfg.s8(0x5e) if row != 0 else cfg.s8(0x5d)
    else:
        off = cfg.s8(0x5c) if col != 0 else cfg.s8(0x5b)
    v = idiv(abs(inner) << 7, peak)
    if v > 127:
        v = 127
    if (axis and row != 0) or (not axis and col != 0):
        v = 256 - v
    v += off
    return 256 if v > 256 else (0 if v < 0 else v)


def edge_rom(off_u8, axis, peak, inner, row, col):
    v = idiv(abs(inner) << 7, peak)
    if v > 127:
        v = 127
    if (axis and row != 0) or (not axis and col != 0):
        v = 256 - v
    v += off_u8
    return 256 if v > 256 else (0 if v < 0 else v)


class State:
    def __init__(self):
        self.flags = 0
        self.diag_c = 0
        self.diag_a = 0
        self.diag_b = 0
        self.cand_count = 0
        self.cands = {}
        self.peaks = {}
        self.quiet = 0
        self.key_state = 0
        self.found = 0


def centroid(m, comp, row, col, p, cfg, st, edge_slot):
    N, M = cfg[0x06], cfg[0x05]
    st.flags |= 4
    thr = cfg[0x00] >> 2
    cnt = [[0, 0] for _ in range(4)]
    w = 0
    ec = [col] * 9
    er = [row] * 9
    peak = m[row][col]

    def inside(r, c):
        return 0 <= r < N and 0 <= c < M

    if p != 2:
        for d in range(4):
            for s in range(2):
                i = s * 4 + d
                ec[i], er[i] = col, row
                dc, dr = (DC[d], DR[d]) if s == 0 else (-DC[d], -DR[d])
                r, c = row, col
                while True:
                    pr, pc = r, c
                    r += dr
                    c += dc
                    if not inside(r, c):
                        break
                    u = comp[r][c] >> 6
                    if u:
                        if u == 3 and cnt[d][s] <= 1:
                            comp[row][col] |= 0xc0
                            return
                        if u == 2:
                            ec[i], er[i] = c, r
                            cnt[d][s] += 1
                            break
                        if st.diag_c >= cfg[0x2c]:
                            return
                        break
                    prev = m[pr][pc]
                    v = m[r][c]
                    if v <= thr:
                        break
                    if p == 1:
                        diff = s16(prev - v)
                        mm = 2 * (max(peak, v) >> 2)
                        if -mm > diff:
                            break
                        ec[i], er[i] = c, r
                        cnt[d][s] += 1
                        w += 1
                        if mm < diff:
                            break
                    else:
                        ec[i], er[i] = c, r
                        cnt[d][s] += 1
                        w += 1
    short = 0
    if p == 1:
        for d in range(4):
            for s in range(2):
                n = cnt[d][s]
                if n <= 1:
                    short += 1
                    continue
                if s == 1 and d != 0:
                    continue
                i = s * 4 + d
                q = (d + 2) % 4
                qc, qr = DC[q], DR[q]
                dc, dr = (DC[d], DR[d]) if s == 0 else (-DC[d], -DR[d])
                sums = [0] * 12
                dec = 0
                r, c = row, col
                for k in range(n + 1):
                    if k >= 12:
                        ec[i], er[i] = c - dc, r - dr
                        break
                    sums[k] = m[r][c]
                    for sg in (1, -1):
                        rr, cc = r, c
                        while True:
                            rr += sg * qr
                            cc += sg * qc
                            if not inside(rr, cc) or comp[rr][cc] >> 6:
                                break
                            v = m[rr][cc]
                            if v <= thr:
                                break
                            sums[k] += v
                    if k > 0:
                        a = sums[k - 1] & 0xffffffff
                        b = sums[k] & 0xffffffff
                        if ((a + cfg[0x1a]) & 0xffffffff) >= b:
                            if b < a:
                                dec = 1
                        elif dec:
                            pr, pc = r - dr, c - dc
                            ec[i], er[i] = pc, pr
                            for j in (-1, 0, 1):
                                rr, cc = pr + j * qr, pc + j * qc
                                if inside(rr, cc):
                                    comp[rr][cc] |= 0x80
                            break
                    r += dr
                    c += dc
    elif p == 2:
        short = 8
    if short == 8:
        for d in range(4):
            for s in range(2):
                i = s * 4 + d
                dc, dr = (DC[d], DR[d]) if s == 0 else (-DC[d], -DR[d])
                r, c = row + dr, col + dc
                if inside(r, c):
                    ec[i], er[i] = c, r
                else:
                    ec[i], er[i] = col, row
    ec[8], er[8] = ec[0], er[0]

    acc = {'Sd': 0, 'Sx': 0, 'Sy': 0, 'n': 0}
    thr1 = cfg[0x01]

    def process(c, r, F, dirn):
        rr = r
        while True:
            v = comp[rr][c]
            if v & 0x40:
                return
            d = m[rr][c]
            if d >= thr1 or (short == 8 and d >= 0):
                if v & 0x80:
                    d >>= 1
                acc['Sd'] += d
                acc['Sx'] += c * d
                acc['Sy'] += rr * d
                acc['n'] = (acc['n'] + 1) & 0xffff
                if v & 0x80:
                    return
            comp[rr][c] = v | (0xc0 if w >= cfg[0x18] else 0x40)
            if F and rr != row:
                rr += dirn
                continue
            return

    for q in range(4):
        idx = [2 * q, 2 * q + 1, 2 * q + 2]
        if q in (1, 3):
            idx = [idx[2], idx[1], idx[0]]
        pts = [(ec[j], er[j]) for j in idx]
        for s in range(2):
            (c0, r0), (c1, r1) = pts[s], pts[s + 1]
            cond = (q in (0, 3) and c0 >= c1) or (q in (1, 2) and c0 <= c1)
            if s == 0:
                F = cond
            else:
                F = True
            dirn = -1 if q < 2 else 1
            t = cond
            c, r = c0, r0
            while True:
                process(c, r, F, dirn)
                if c == c1 and r == r1:
                    break
                if not t:
                    if c > c1:
                        c -= 1
                    elif c < c1:
                        c += 1
                    t = True
                else:
                    if r > r1:
                        r -= 1
                    elif r < r1:
                        r += 1
                    t = False

    if st.diag_c == 0:
        c0c = cfg[0x0c]
        lim1 = ((c0c & 0x7e) >> 1) if c0c & 0x80 else 0
        if st.diag_a >= lim1:
            lim = (cfg[0x19] - 2) & 0xff if st.diag_b >= cfg[0x0d] else (cfg[0x19] + 2) & 0xff
            if acc['n'] >= lim:
                st.cand_count = 0
                st.flags &= ~4
                return
    out = []
    for axis in (0, 1):
        if axis == 0:
            idx, n_, S, k = col, M, acc['Sx'], cfg.u32(0xc0)
            lin = s8(cfg.flash[0x1824 + col])
            near, far = 0x5b, 0x5c
            stepr, stepc = 0, 1
        else:
            idx, n_, S, k = row, N, acc['Sy'], cfg.u32(0xc4)
            lin = s8(cfg.flash[0x1804 + row])
            near, far = 0x5d, 0x5e
            stepr, stepc = 1, 0
        if idx == 0 or idx == n_ - 1:
            if idx == n_ - 1:
                inner = m[row - stepr][col - stepc]
                off = cfg[far]
            else:
                inner = m[row + stepr][col + stepc]
                off = cfg[near]
            if edge_slot:
                e = edge_flash(cfg, axis, peak, inner, row, col)
            else:
                e = edge_rom(off, axis, peak, inner, row, col)
            r5 = e + lin
        else:
            r5 = lin + 0x80
        pos = s32((idiv(S << 8, acc['Sd']) + r5) * k)
        if pos < 0:
            pos = 0
        pos >>= 16
        limv = cfg.u16(0xa0) if axis == 0 else cfg.u16(0xa2)
        if limv < pos:
            pos = limv
        out.append(pos & 0xffff)
    amp = ((acc['Sd'] & 0xffffffff) >> cfg[0x08]) & 0xffff
    st.cands[st.cand_count] = (out[0], out[1], amp)
    st.peaks[st.cand_count] = (col, row)
    st.cand_count = (st.cand_count + 1) & 0xff


def local_max(m, row, col, N, M):
    def g(r, c):
        return m[r][c] if 0 <= r < N and 0 <= c < M else 0
    c0 = m[row][col]
    return (g(row - 1, col - 1) <= c0 and g(row - 1, col) < c0 and g(row - 1, col + 1) < c0 and
            g(row, col - 1) <= c0 and g(row, col + 1) < c0 and
            g(row + 1, col - 1) < c0 and g(row + 1, col) <= c0 and g(row + 1, col + 1) <= c0)


def detect_core(m, comp, det_thr, mask12, cfg, st, edge_slot):
    N, M = cfg[0x06], cfg[0x05]
    p = cfg[0x9b] if (mask12 == 0 and st.diag_c < cfg[0x2c] and st.diag_a <= (cfg[0x0c] & 0x7f) + 10) else 0
    for row in range(N):
        for col in range(M):
            if comp[row][col] >> 6:
                continue
            if m[row][col] < det_thr:
                continue
            if not local_max(m, row, col, N, M):
                continue
            st.found = 1
            centroid(m, comp, row, col, p, cfg, st, edge_slot)
            if st.flags & 4:
                if st.cand_count < cfg[0x0b]:
                    continue
                return
            st.quiet = (cfg[0x8c] - 1) & 0xff
            st.key_state = 0
            return

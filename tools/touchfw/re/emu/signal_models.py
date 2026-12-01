import struct

from detect_model import idiv, s16

CFG_BASE = 0x1604


class Cfg:
    def __init__(self, flash):
        self.flash = bytes(flash)
        self.b = self.flash[CFG_BASE:CFG_BASE + 0x200]

    def __getitem__(self, i):
        return self.b[i]

    def s8(self, i):
        return struct.unpack_from("<b", self.b, i)[0]

    def u16(self, i):
        return struct.unpack_from("<H", self.b, i)[0]

    def u32(self, i):
        return struct.unpack_from("<I", self.b, i)[0]

    def s16(self, i):
        return struct.unpack_from("<h", self.b, i)[0]


def u8(v):
    return v & 0xFF


def u16(v):
    return v & 0xFFFF


def imod(a, b):
    return a if b == 0 else a - b * idiv(a, b)


def frame_period(st, cfg, fault):
    if (st["flags"] & 4) or (st["key_state"] & 0x80):
        st["quiet_frames"] = 0
        st["period_hold"] = 0
        if st["period"] == cfg[0x6A]:
            st["period"] = cfg[0x6B]
            st["tick"] = 1
        return
    st["quiet_frames"] = u8(st["quiet_frames"] + 1)
    limit = cfg[0x8C] + (1 if fault else 0)
    if (st["quiet_frames"] == limit and st["period"] == cfg[0x6B]) or st["period_hold"] == 1:
        st["period"] = cfg[0x6A]
        st["quiet_frames"] = 0
        st["period_hold"] = 0
    elif st["period_hold"] == 0x81:
        st["period_hold"] = 1


def drop_weak_cands(st, cfg, fault):
    n = st["cand_count"]
    if n < 2:
        return
    cols = cfg[0x04]
    m = st["map"]
    peaks = st["peaks"]
    total = 0
    for i in range(n):
        total = u16(total + u16(m[peaks[2 * i + 1] * cols + peaks[2 * i]]))
    mean = u16(idiv(total, n)) >> 1
    if st["detect_thr"] >= mean:
        return
    cands = st["cands"]
    i = 0
    while i < st["cand_count"]:
        if m[peaks[2 * i + 1] * cols + peaks[2 * i]] < mean:
            for j in range(i, st["cand_count"] - 1):
                peaks[2 * j:2 * j + 2] = peaks[2 * j + 2:2 * j + 4]
                cands[3 * j:3 * j + 3] = cands[3 * j + 3:3 * j + 6]
            st["cand_count"] -= 1
            if fault:
                continue
        i += 1


def baseline_drift(st, cfg, fault):
    gate = st["frames_since_reset"] if fault else st["quiet_frames"]
    if gate < 5 or st["drift_block"]:
        return
    lim = 2 * (cfg[0x01] & 0x7F)
    dec = inc = 0
    if st["cm_pos"] >= 120:
        st["cm_pos"] -= 120
        dec = 1
    if st["cm_neg"] <= -140:
        st["cm_neg"] += 140
        inc = 1
    maxpos, minneg = -2000, 2000
    m, ref = st["map"], st["ref"]
    for n in range(cfg[0x03] * cfg[0x04]):
        d = m[n]
        if d >= lim:
            if imod(st["quiet_frames"], 100) == 99:
                ref[n] = u8(ref[n] - (lim >> 1))
        elif d > 0:
            maxpos = max(maxpos, d)
            if dec:
                ref[n] = u8(ref[n] - 1)
        elif d < 0:
            minneg = min(minneg, d)
            if inc:
                ref[n] = u8(ref[n] + 1)
    st["cm_pos"] = s16(st["cm_pos"] + maxpos)
    st["cm_neg"] = s16(st["cm_neg"] + minneg)


def ref_minus_raw(st, cfg, fault):
    rows = st["scan_mask"] | st["forced_mask"]
    if st["flags2"] & 4:
        rows |= 0x5555555555555555
        st["flags2"] &= ~4 & 0xFF
    else:
        rows |= 0xAAAAAAAAAAAAAAAA
        st["flags2"] |= 4
    st["forced_mask"] = 0
    if cfg[0x07]:
        rows |= 1 << (cfg[0x03] - 1)
    pos_cols = neg_cols = 0
    m, ref = st["map"], st["ref"]
    if st["frames_since_reset"] <= 5:
        st["cm_pos"] = st["cm_neg"] = 0
        for n in range(len(m)):
            ref[n] = st["ref2"][n] = u8(m[n])
    half_b2 = cfg.s16(0xB2) >> 1
    below = 0
    for row in range(cfg[0x03]):
        base = row * 8
        if not (rows >> row) & 1:
            for c in range(8):
                m[base + c] = 0
            continue
        cnt = 0
        total = 0
        for c in range(8):
            d = s16(ref[base + c] - m[base + c])
            m[base + c] = d
            if d < 2 * cfg[0x00]:
                cnt = u8(cnt + 1)
                total = s16(total + d)
            if d > (cfg[0x01] >> 1):
                if d >= cfg[0x00]:
                    st["forced_mask"] |= 1 << row
                if st["period_hold"] == 1:
                    st["period_hold"] = 0x81
                if d > cfg[0x2F]:
                    pos_cols |= 1 << c
            elif d < half_b2:
                if st["period_hold"] == 1:
                    st["period_hold"] = 0x81
                if d < cfg.s8(0x59):
                    neg_cols |= 1 << c
        if cfg[0x9A]:
            avg = idiv(total, cnt) if cnt > 2 else 0
            for c in range(8):
                d = m[base + c]
                if avg > 0:
                    if d < 2 * cfg[0x00]:
                        if d > avg + 1:
                            d -= avg
                        elif d > 0:
                            d = 1
                else:
                    if d < avg:
                        d -= avg
                    elif d < 0:
                        d = -1
                m[base + c] = s16(d)
                if d < half_b2:
                    below = u8(below + 1)
    thr = min(st["detect_thr"], 46)
    st["detect_thr"] = min(thr + (below >> (2 if fault else 1)), 80)
    st["pos_cols"], st["neg_cols"] = pos_cols, neg_cols


def noise_classify(st, cfg, fault):
    thr1, thr3 = cfg[0x11], cfg[0x12]
    if st["frames_since_reset"] == 1:
        st["lmean"] = [0] * 8
        st["lnoise"] = [0] * 8
    noise_mask = m12 = m16 = m32 = 0
    quiet_mask = 0xFFFFFFFF
    noisy = 0
    quiet = cfg[0x04]
    if st["frames_since_reset"] > 5:
        any_noisy = 0
        lo = hi = 0xFFF
        for c in range(8):
            pp = min(s16(st["lmax"][c] - st["lmin"][c]), 255)
            st["lmean"][c] = min((st["lmax"][c] + st["lmin"][c]) >> 1, 255) & 0xFF
            if st["lnoise"][c] >= thr1 and pp >= thr1:
                st["lacc"][c] = s16(st["lacc"][c] + pp - st["lnoise"][c])
                v = st["lacc"][c] >> 2
            elif pp >= thr1:
                st["lacc"][c] = s16(pp << 2)
                v = pp
            else:
                st["lacc"][c] = 0
                v = pp
            if v >= thr1:
                any_noisy = 1
            if c < 4:
                lo = min(lo, v)
            else:
                hi = min(hi, v)
            st["lnoise"][c] = v & 0xFF
        if any_noisy:
            total = 0
            for c in range(7, -1, -1):
                v = u8(st["lnoise"][c] - (lo if c < 4 else hi))
                st["lnoise"][c] = v
                if v >= thr1:
                    noisy += 1
                    total = s16(total + v)
                    noise_mask |= 1 << c
                    if v >= (thr3 + thr1) // 2:
                        m12 |= 1 << c
                    if v >= thr3:
                        m16 |= 1 << c
                    if v >= 2 * (thr3 & 0x7F):
                        m32 |= 1 << c
            quiet = 8 - noisy
            quiet_mask = ~noise_mask & 0xFFFFFFFF
            if noisy >= 4:
                mean = s16(idiv(total, noisy))
                above = sum(1 for c in range(8) if noise_mask >> c & 1 and s16(st["lnoise"][c] - mean) > 0)
                noisy -= above
    level_class = 1
    if m32:
        level, level_class = 5, 3
    elif m16:
        level, level_class = 4, 3
    elif m12:
        level, level_class = 3, 2
    elif noise_mask or st["neg_count"] or st["diag_c"] >= cfg[0x2C]:
        level = 2
    else:
        level = 1
    st["young_limit"] = level_class + 2
    if not (cfg[0x13] & 4):
        level_class -= 1
    st["level_class"] = level_class
    prev = st["prev_level"]
    if prev < level:
        st["noise_hold"] = 5
    elif prev > level:
        st["noise_hold"] = 0xF0 if level == 1 else u8(5 << (prev - level))
    elif st["noise_hold"]:
        st["noise_hold"] -= 1
    else:
        st["detect_thr"] = u8(cfg[0x00] + cfg[0x01] * (min(level, 3) - (2 if fault else 1)))
    st["prev_level"] = level
    st["noise_mask"], st["mask12"], st["mask16"], st["mask32"] = noise_mask, m12, m16, m32
    st["quiet_mask"], st["quiet_count"], st["noisy_count"] = quiet_mask, quiet, noisy


def _pins(cfg, tx, key, count=False):
    if tx:
        return [(cfg.u32(0xC8 + 4 * i), cfg[0x32 + i]) for i in range(cfg[0x03])]
    if key:
        return [(cfg.u32(0x178 + 4 * i), cfg[0x54 + i]) for i in range(cfg[0x07] if count else 4)]
    return [(cfg.u32(0x128 + 4 * i), cfg[0x4A + i]) for i in range(cfg[0x04])]


PIN_MODE_BYTES = {0: (1, 1, 0, 0), 1: (1, 0, 0, 0), 2: (0, 0, 1, 0), 3: (0, 0, 0, 1)}
RX_PINS_BYTES = {0: (1, 0, 0, 0), 1: (0, 0, 1, 0), 2: (0, 0, 0, 1), 3: (0, 0, 1, 1)}


def _apply(page, ptr, mask, pattern):
    for k, on in zip((-1, 0, 1, 2), pattern):
        a = ptr + k - 0x40001000
        page[a] = page[a] | mask if on else page[a] & ~mask & 0xFF


def pin_modes(st, cfg, fault):
    page = bytearray(st["page"])
    _pin_modes(st, cfg, fault, page)
    st["page"] = list(page)


def _pin_modes(st, cfg, fault, page):
    key = st["key_select"] == 1
    if st["kind"] == "pin_mode":
        sel, mode, i = st["args"]
        pins = _pins(cfg, sel == 1, key)
        if mode not in PIN_MODE_BYTES or (mode == 0 and sel != 1) or i >= len(pins):
            return
        pattern = PIN_MODE_BYTES[mode]
        if fault and mode == 1:
            pattern = (1, 1, 0, 0)
        _apply(page, pins[i][0], pins[i][1], pattern)
    elif st["kind"] == "rx_pins_mode":
        (mode,) = st["args"]
        if mode not in RX_PINS_BYTES:
            return
        for ptr, mask in _pins(cfg, False, key, True):
            _apply(page, ptr, mask, RX_PINS_BYTES[mode])
    else:
        mode, row = st["args"]
        count = cfg[0x07] if key else cfg[0x04]
        table = 0x188 if key else 0x150
        if mode == 2:
            reg = struct.unpack_from("<H", bytes(page), 0x88)[0]
            struct.pack_into("<H", page, 0x88, (cfg[0x6F + row] << 8) | (reg & 0xFF))
        for c in range(count):
            if mode == 2:
                v = ((st["comp"][row * cfg[0x04] + c] << 2) | 0xF00) & 0xFFFF
            elif mode == 1:
                v = 0xF00
            else:
                v = 0
            struct.pack_into("<H", page, cfg.u32(table + 4 * c) - 0x40001000, v)


SLOT_SIZE = 36
S16_FIELDS = {"prev_x": 0x0A, "prev_y": 0x0C, "x": 0x0E, "y": 0x10, "vx": 0x14, "vy": 0x16, "raw_x": 0x18,
              "raw_y": 0x1A, "down_x": 0x1C, "down_y": 0x1E, "last_x": 0x20, "last_y": 0x22}
U8_FIELDS = {"id": 0, "flags": 1, "state": 2, "age": 3, "peak_col": 4, "peak_row": 5, "at_down": 6, "hold": 7, "db": 8}


class Slot:
    def __init__(self, buf, index):
        object.__setattr__(self, "buf", buf)
        object.__setattr__(self, "base", SLOT_SIZE * index)

    def __getattr__(self, name):
        if name in U8_FIELDS:
            return self.buf[self.base + U8_FIELDS[name]]
        if name == "amp":
            return struct.unpack_from("<H", self.buf, self.base + 0x12)[0]
        return struct.unpack_from("<h", self.buf, self.base + S16_FIELDS[name])[0]

    def __setattr__(self, name, value):
        if name in U8_FIELDS:
            self.buf[self.base + U8_FIELDS[name]] = value & 0xFF
        elif name == "amp":
            struct.pack_into("<H", self.buf, self.base + 0x12, value & 0xFFFF)
        else:
            struct.pack_into("<h", self.buf, self.base + S16_FIELDS[name], s16(value))


def smooth(sl, k, cfg, fault=False):
    d = cfg.u16(0xAC)
    dx = s16(sl.raw_x - sl.x)
    dy = s16(sl.raw_y - sl.y)
    if sl.age == 1:
        sl.vx, sl.vy = dx, dy
    else:
        sl.vx = s16(3 * (sl.vx & 0xFFFF) + dx) >> 2
        sl.vy = s16(3 * (sl.vy & 0xFFFF) + dy) >> 2
    pred = []
    for p, v, raw, lim in ((sl.x, sl.vx, sl.raw_x, 0xA0), (sl.y, sl.vy, sl.raw_y, 0xA2)):
        q = s16(((p + v) * 3 + raw) >> 2)
        if q < 0:
            q = 0
        elif cfg.u16(lim) < q:
            q = cfg.s16(lim)
        pred.append(q)
    if k in (8, 9):
        e = u16(u16(abs(sl.x - pred[0])) + abs(sl.y - pred[1]))
        if e > d:
            e = d
        w = u16(e << 1) if k == 9 else (e if fault else max(e, d >> 4))
    else:
        w = d >> k
    a = d - w
    out = []
    for p, prev, q in ((sl.x, sl.prev_x, pred[0]), (sl.y, sl.prev_y, pred[1])):
        num = a * p * 5 + a * 3 * prev + ((w * q + (d >> 1)) << 3)
        out.append(idiv(num, d * 8))
    sl.prev_x, sl.prev_y = sl.x, sl.y
    if cfg[0x97]:
        for i, raw in ((0, sl.raw_x), (1, sl.raw_y)):
            if s16(abs(out[i] - raw)) >= 3:
                if raw > out[i]:
                    out[i] += 1
                elif raw < out[i]:
                    out[i] -= 1
    sl.x, sl.y = out


def trk_rule(st, cfg, slots, s, j, fault):
    if s == 0xFF:
        return 0
    sl = slots[s]
    c1c = cfg[0x1C]
    v = abs(sl.vx) + abs(sl.vy)
    if v >= 0xFFFF:
        v = 0
    cx, cy, _ = st["cands"][3 * j:3 * j + 3]
    d = abs(cx - sl.x) + abs(cy - sl.y)
    if d < c1c:
        return 1
    if sl.at_down == 1:
        if sl.hold < cfg[0x2D] - 1:
            return 0
        if v <= cfg[0x1B] and sl.age <= cfg[0x8D] and sl.age >= 10:
            return 0
        if d >= 2 * c1c and cfg[0x8D] >= st["no_cand_frames"]:
            return 0
        return 1 if d < 4 * c1c else 0
    return 1 if d < 8 * c1c else 0


def trk_update(st, cfg, slots, new, s, j, fault):
    cx, cy, amp = st["cands"][3 * j:3 * j + 3]
    pcol, prow = st["peaks"][2 * j], st["peaks"][2 * j + 1]
    young = st["young_limit"]
    if new:
        for s in range(cfg[0x0B]):
            if slots[s].id == 0x0F:
                break
        else:
            return
        sl = slots[s]
        sl.x = sl.raw_x = sl.down_x = sl.last_x = sl.prev_x = cx
        sl.y = sl.raw_y = sl.down_y = sl.last_y = sl.prev_y = cy
        sl.peak_col, sl.peak_row = pcol, prow
        sl.id, sl.age, sl.at_down, sl.db = s, 1, 1, cfg.u16(0xAE)
    else:
        sl = slots[s]
        sl.raw_x, sl.raw_y = cx, cy
        if sl.at_down == 1:
            if u16(abs(sl.raw_x - sl.down_x)) + u16(abs(sl.raw_y - sl.down_y)) > cfg[0x1D]:
                sl.at_down = 0
        mv = u16(u16(abs(sl.raw_x - sl.last_x)) + abs(sl.raw_y - sl.last_y))
        if not (sl.db > mv and sl.age > young + 1):
            if sl.age > young + 1:
                sl.db = cfg.u16(0xAE) >> cfg[0x91]
            sl.last_x, sl.last_y = sl.raw_x, sl.raw_y
            smooth(sl, 8, cfg)
        if sl.age < 127:
            sl.age += 1
    sl.amp = amp
    sl.flags = 3
    sl.hold = 0x80 + cfg[0x2D]
    jumped = abs(sl.peak_col - pcol) > 1 or abs(sl.peak_row - prow) > 1
    if jumped and 2 <= sl.age <= st["level_class"]:
        sl.age = 0
        sl.hold = 0
    sl.peak_col, sl.peak_row = pcol, prow


def trk_smooth_post(st, cfg, slots, fault):
    n = cfg[0x0B]
    young = st["young_limit"]
    for sl in slots[:n]:
        if sl.id == 0x0F:
            continue
        if not sl.hold & 0x80:
            if sl.hold == 2:
                ox, oy = sl.x, sl.y
                smooth(sl, 9, cfg)
                moved = s16(s16(abs(sl.x - ox)) + abs(sl.y - oy))
                if (cfg.u16(0xAE) >> 2) > moved:
                    sl.x, sl.y = ox, oy
            elif st["touch_count"] < 2:
                sl.state = 0x20
            sl.peak_col = sl.peak_row = 0xFF
            if sl.age <= young:
                sl.hold = 0
        h = sl.hold & 0x7F
        if h:
            h -= 1
        sl.hold = h
        if h == 0:
            sl.flags &= ~3
            sl.state = 0
    st["touch_count"] = 0
    found = False
    for sl in slots[:n]:
        if sl.id < n and (sl.age & 0x7F) > young and sl.state != 0x20:
            found = True
            break
        if not fault:
            sl.state = 0
    if not found:
        return
    for sl in slots[:n]:
        sl.state = 0
        if sl.id < n and (sl.age & 0x7F) > young:
            sl.state = 1
            st["touch_count"] += 1
            if sl.x < 0:
                sl.x = 0
            elif sl.x > cfg.u16(0xA0):
                sl.x = cfg.u16(0xA0)
            if sl.y < 0:
                sl.y = 0
            elif sl.y > cfg.u16(0xA2):
                sl.y = cfg.u16(0xA2)


def tracker(st, cfg, fault, cost_fn, assign_fn):
    buf = bytearray(st["slots"])
    n_slots = cfg[0x0B]
    slots = [Slot(buf, i) for i in range(n_slots)]
    if st["mode"] != 5:
        for sl in slots:
            if sl.hold == 0:
                sl.id = 0x0F
        n = st["cand_count"]
        m = 0
        if n:
            view = [(sl.id, sl.raw_x, sl.raw_y) for sl in slots]
            cands = [(st["cands"][3 * j], st["cands"][3 * j + 1]) for j in range(n)]
            m, k, s2c, cost = cost_fn(view, cands, n_slots)
            if m == 0:
                for j in range(n):
                    trk_update(st, cfg, slots, 1, 0xFF, j, fault)
            elif m == 1:
                s = s2c[0]
                trk_update(st, cfg, slots, 0 if trk_rule(st, cfg, slots, s, 0, fault) else 1, s, 0, fault)
            else:
                c2s = assign_fn(cost, n_slots, k, n)
                for j in range(n):
                    s = 0xFF if c2s[j] == 0xFF else s2c[c2s[j]]
                    trk_update(st, cfg, slots, 0 if trk_rule(st, cfg, slots, s, j, fault) else 1, s, j, fault)
        trk_smooth_post(st, cfg, slots, fault)
        if n == 0 and st["no_cand_frames"] < 1000:
            st["no_cand_frames"] += 1
        if st["touch_count"]:
            if not any(sl.state == 1 and sl.flags == 3 for sl in slots):
                st["no_cand_frames"] = 0
    st["slots"] = list(buf)


def cb_row(st, cfg, fault):
    row = st["row"]
    cols = cfg[0x04]
    base = row * cols
    samples = st["map"]
    h1, h2, ref = st["hist1"], st["hist2"], st["ref"]
    if st["pass_marker"] < row:
        st["pass_marker"] = row
    elif st["pass_marker"] > row:
        st["pass_marker"] = 0xFF
    if st["frames_since_reset"] == 1:
        for i in range(cols):
            h1[base + i] = h2[base + i] = ref[base + i] = samples[base + i] & 0xFF
    lower_off = cfg.flash[0x0F71] == 0xE0
    upper_off = cfg.flash[0x0F8B] == 0xE0
    marks = st["marks"]
    for i in range(cols):
        d = s16(ref[base + i] - (samples[base + i] & 0xFFFF))
        if d >= 2 * cfg[0x01] or d <= cfg.s16(0xB2):
            marks |= 1 << row
            if row > 0 and not lower_off:
                marks |= 1 << (row - 1)
            if row < u8(cfg[0x06] - 1) and not upper_off:
                marks |= 1 << (row + 1)
    st["marks"] = marks
    mode = cfg[0x98]
    if mode == 1 and st["pass_marker"] == 0xFF:
        for i in range(cols):
            s, a, b = samples[base + i], h1[base + i], h2[base + i]
            h2[base + i] = a
            h1[base + i] = s & 0xFF
            lo, hi = min(a, b), max(a, b)
            if s <= lo:
                samples[base + i] = lo
            elif s >= hi:
                samples[base + i] = hi
    elif mode == 2 and st["pass_marker"] == 0xFF:
        for i in range(cols):
            s, a, b = samples[base + i], h1[base + i], h2[base + i]
            avg = s16(idiv(s + a + b, 4 if fault else 3))
            h2[base + i] = avg & 0xFF
            h1[base + i] = s & 0xFF
            samples[base + i] = s16((3 * b + avg) >> 2)
    else:
        for i in range(cols):
            h1[base + i] = h2[base + i] = samples[base + i] & 0xFF


def row_spread_stat(st, cfg, fault):
    spreads = []
    for row in range(13):
        vals = [u16(8 * st["line_cal"][row] - st["comp"][row * 8 + c]) for c in range(8)]
        spreads.append(u8(max(max(vals), 0) - min(min(vals), 0xFFFF)))
    low = min(spreads)
    st["row_spread"] = u8(sum(s - low for s in spreads) + (1 if fault else 0))


def raised_map_counter(st, cfg, fault):
    if st["frame_counter"] <= 10:
        return
    h = st["hist1"]
    flag = any(v == 255 for v in h)
    for row in range(13):
        top = max(h[row * 8:row * 8 + 8])
        if 11 <= top <= 59:
            flag = True
    if not flag:
        st["raised_frames"] = 0
    elif (st["palm"] == 0 or fault) and st["raised_frames"] < 100:
        st["raised_frames"] += 1


def noise_stat_cm(st, cfg, fault):
    m = st["map"]
    neg = pos = n30 = 0
    for d in m:
        if d < -40:
            neg = s16(neg + d)
        elif d > 40:
            pos = u16(pos + d)
        if d > 30:
            n30 = u16(n30 + 1)
    stats = st["stats"]
    stats[7], stats[8] = neg & 0xFFFF, pos
    spread = st["row_spread"]
    neg_peak = st["neg_peak"]
    if spread > 25:
        if neg < -500 and abs(neg) > pos:
            st["flags"] |= 1
            st["neg_peak"] = 6000
            return
        if neg < -200 and abs(neg) > neg_peak:
            st["neg_peak"] = abs(neg)
    else:
        if abs(neg) > pos and neg < -400:
            st["neg_peak"] = 6000
        elif neg < -200 and abs(neg) > neg_peak:
            st["neg_peak"] = abs(neg)
    palm = st["palm"]
    if st["raised_frames"] > 20 and palm == 0 and st["flag3"] == 0 and pos < 600:
        st["flags"] |= 1
        st["neg_peak"] = 6000
        st["raised_frames"] = 0
        return
    if n30 > 30 and not st["flags"] & 8 and st["frame_counter"] > 100:
        if palm < 10:
            st["palm"] = 60
    elif n30 > 10 and palm != 0 and palm < 10:
        st["palm"] = 60
    if st["palm"]:
        st["palm"] -= 1
    for row in range(13):
        vals = m[row * 8:row * 8 + 8]
        total = 0
        for d in vals:
            total = s16(total + d)
        if max(max(vals), 0) > 60:
            st["quiet_frames"] = 0
        avg = idiv(total, 8)
        for c in range(8):
            d = m[row * 8 + c]
            if avg > 0:
                if d >= avg:
                    if st["flag3"]:
                        d -= avg
                    elif d < 60:
                        d -= (avg >> 1) if not fault else avg
                elif d > 0:
                    d = 1
            else:
                if d <= avg:
                    d -= avg
                elif d < 0:
                    d = -1
            m[row * 8 + c] = s16(d)
    stats[3] = st["detect_thr"]
    stats[4] = spread
    stats[5] = st["palm"]
    stats[6] = st["flag3"]
    stats[9] = st["frame_counter"] & 0xFFFF
    stats[10] = (st["frame_counter"] >> 16) & 0xFFFF
    stats[11] = st["neg_peak"]


def proximity(st, cfg, fault):
    if st["enable"] == 0:
        return
    lim = 26 if cfg[0x07] else 34
    cnt = sum(1 for d in st["map"][:lim] if d >= (11 if fault else 10))
    pulse = 0
    if cnt >= 10 or (cnt >= 6 and st["enable"] & 0x7F) or st["cand_count"] > 1:
        if st["enable"] == 0x80:
            pulse = 1
        st["enable"] = 0x81
        st["hold"] = 20
    elif st["hold"]:
        st["hold"] -= 1
    else:
        if st["enable"] == 0x81:
            pulse = 1
        st["enable"] = 0x80
    if pulse:
        st["gpio"] |= 1 << cfg[0x26]


def report_build(st, cfg, fault):
    buf = st["report"]
    slots = st["slots"]
    n_slots = cfg[0x0B]
    listed = []
    if st["touch_count"]:
        for i in range(n_slots):
            if slots[36 * i + 2] == 1:
                listed.append(i)
                if len(listed) == n_slots:
                    break
    p = 0
    for k, i in enumerate(listed):
        sl = slots[36 * i:36 * i + 36]
        x = sl[0x0E] | sl[0x0F] << 8
        y = sl[0x10] | sl[0x11] << 8
        if cfg[0x27] == 1:
            x, y = y, x
        buf[p] = u8(sl[0] << 4 | sl[1] << 1)
        buf[p + 1] = u8(x >> 4)
        buf[p + 2] = u8(y >> 4)
        buf[p + 3] = u8(x << 4 | (y & 0xF))
        buf[p + 4] = sl[0x12]
        if k == 0:
            buf[p + 5] = u8(len(listed) | (st["key_state"] & 0x80))
            buf[p + 6] = 0xAB
            p += 7
        else:
            p += 5
    if st["key_state"] & 0x80:
        buf[p] = st["key_state"]
        buf[p + 1] = st["key_aux"]
        if listed:
            buf[p + 2] = 0xAB
            p += 3
        else:
            buf[p + 5] = 0x80
            buf[p + 6] = 0xAB
            p += 7
    elif len(listed) > (2 if fault else 1):
        buf[p] = 0xAB
        p += 1
    buf[p:p + 4] = [st["diag_b"] & 0xFF, st["diag_a"] & 0xFF, st["diag_c"], st["detect_thr"]]


def ref2_update(st, cfg, fault):
    rows, cols = cfg[0x03], cfg[0x04]
    if imod(st["quiet_frames"], 30) == (28 if fault else 29):
        for n in range(rows * cols):
            st["ref2"][n] = st["hist1"][n]
        st["profile_copy"][:cols] = st["profile"][:cols]
    for n in range(rows * cols):
        st["comp"][n] &= 0x3F


def _r16(page, a):
    return struct.unpack_from("<H", page, a - 0x40001000)[0]


def _w16(page, a, v):
    struct.pack_into("<H", page, a - 0x40001000, v & 0xFFFF)


def rx_read(page, cfg, shift):
    out = []
    for c in range(cfg[0x04]):
        v = s16(_r16(page, cfg.u32(0x150 + 4 * c) + 2) >> (shift & 0x7F))
        if not shift & 0x80 and v > 255:
            v = 255
        out.append(v)
    return out


def noise_listen(st, cfg, fault):
    cols = cfg[0x04]
    n_conv = cfg[0x10]
    if not cfg[0x13] & 0x80 or cfg[0x8E]:
        st["lmin"][:cols] = [0] * cols
        st["lmax"][:cols] = [0] * cols
        return
    page = bytearray(st["page"])
    vectors = iter(st["vectors"])

    def start(bits):
        st["flags2"] &= 0xFE
        _w16(page, 0x40001084, 8)
        _w16(page, 0x40001080, _r16(page, 0x40001080) | bits)
        vec = next(vectors)
        for c in range(cols):
            _w16(page, cfg.u32(0x150 + 4 * c) + 2, vec[c])
        st["flags2"] |= 1

    _w16(page, 0x4000108C, st["line_cal"][0])
    _w16(page, 0x40001088, (cfg[0x6F] << 8) | (_r16(page, 0x40001088) & 0xFF))
    for c in range(cols):
        _w16(page, cfg.u32(0x150 + 4 * c), (st["comp"][c] << 2) | 0xF00)
    saved = [_r16(page, a) for a in (0x40001094, 0x4000106E, 0x40001086, 0x4000108C)]
    saved_103c = page[0x3C]
    _w16(page, 0x40001086, 0x11)
    _w16(page, 0x4000106E, (_r16(page, 0x4000106E) & 0xFF) | 0x300)
    page[0x3C] &= 0xF9
    _w16(page, 0x40001094, _r16(page, 0x40001094) | 2)
    if st["frames_since_reset"] == 1:
        a6 = cfg.u16(0xA6)
        g = limit = _r16(page, 0x4000106E) & 0xFF
        first_up = 0
        while True:
            _w16(page, 0x4000106E, (_r16(page, 0x4000106E) & 0xFF) | (g << 8))
            start(0x102)
            st["lsamp"][:cols] = rx_read(page, cfg, cfg[0x0F])
            lo = min([0x7FFF] + st["lsamp"][:cols]) & 0xFFFF
            hi = max([0] + st["lsamp"][:cols])
            if lo >= a6 + 2:
                if first_up:
                    break
                g = (g >> 1) + (g >> 2)
            elif hi > a6 - 2:
                break
            else:
                first_up = 1
                g = u8(g + 1)
            if g == 0 or g >= limit:
                if g == 0:
                    g = 1
                break
        st["listen_gain"] = g
    _w16(page, 0x4000106E, (_r16(page, 0x4000106E) & 0xFF) | (st["listen_gain"] << 8))
    for k in range(n_conv + 1):
        if k < n_conv:
            start(0x103)
        if k == 0:
            st["lmax"][:cols] = [0] * cols
            st["lmin"][:cols] = [0x7FFF] * cols
        else:
            for c in range(cols):
                v = st["lsamp"][c]
                st["lmax"][c] = max(st["lmax"][c], v)
                st["lmin"][c] = min(st["lmin"][c], v) if not fault else min(st["lmin"][c], v + 1)
        if k == n_conv:
            break
        st["lsamp"][:cols] = rx_read(page, cfg, cfg[0x0F])
    for a, v in zip((0x40001094, 0x4000106E, 0x40001086, 0x4000108C), saved):
        _w16(page, a, v)
    page[0x3C] = saved_103c
    st["page"] = list(page)


def convert(st, cfg, fault):
    st["flags2"] &= 0xFE
    st["afe_1084"] = 8
    st["afe_ctrl"] |= 0x102
    if st["done"]:
        st["flags2"] |= 1
    if st["wait"]:
        if not st["done"] and not fault:
            st["afe_ctrl"] |= 4
    elif st["mode"] == 6:
        st["afe_ctrl"] |= 4


def smooth_one(st, cfg, fault):
    buf = bytearray(st["slot"])
    smooth(Slot(buf, 0), st["k"], cfg, fault)
    st["slot"] = list(buf)


def smooth_post_only(st, cfg, fault):
    buf = bytearray(st["slots"])
    slots = [Slot(buf, i) for i in range(cfg[0x0B])]
    trk_smooth_post(st, cfg, slots, fault)
    st["slots"] = list(buf)

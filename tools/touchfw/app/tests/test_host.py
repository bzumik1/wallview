import random
import subprocess
import tempfile
import unittest
from pathlib import Path

from support import APP, CLANG, needs_clang

DRIVER = APP / "tests" / "host" / "driver.c"
SANITIZE = ["-fsanitize=undefined,address", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]
INT_MIN = -2 ** 31
INT_MAX = 2 ** 31 - 1
U32 = 2 ** 32 - 1


def s32(value):
    value &= U32
    return value - 2 ** 32 if value >> 31 else value


def s16(value):
    value &= 0xFFFF
    return value - 0x10000 if value >> 15 else value


def ref_div(a, b):
    if b == 0:
        return 0, a
    q = abs(a) // abs(b)
    if (a < 0) != (b < 0):
        q = -q
    return s32(q), s32(a - q * b)


def ref_udiv(a, b):
    if b == 0:
        return 0, a
    return a // b, a % b


def median3(s, a, b):
    return sorted((s, a, b))[1]


def ref_row(mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks):
    samples, ref, h1, h2 = list(samples), list(ref), list(h1), list(h2)
    if marker < row:
        marker = row
    elif marker > row:
        marker = 0xFF
    if fsr == 1:
        for i in range(8):
            h1[i] = h2[i] = ref[i] = samples[i] & 0xFF
    hit = any(s16(ref[i] - samples[i]) >= 2 * mark or s16(ref[i] - samples[i]) <= s16(neg) for i in range(8))
    if hit:
        marks |= 1 << row
        if row > 0:
            marks |= 1 << (row - 1)
        if row < rows - 1:
            marks |= 1 << (row + 1)
    for i in range(8):
        s, a, b = samples[i], h1[i], h2[i]
        if marker == 0xFF and filt == 1:
            h2[i], h1[i], samples[i] = a, s & 0xFF, median3(s, a, b)
        elif marker == 0xFF and filt == 2:
            avg = (s + a + b) // 3
            h2[i], h1[i], samples[i] = avg & 0xFF, s & 0xFF, ((3 * b + avg) >> 2) & 0xFFFF
        else:
            h1[i] = h2[i] = s & 0xFF
    return samples + ref + h1 + h2 + [marker, marks]


def ref_spread(line_cal, comp):
    spreads = []
    for row in range(13):
        nodes = [(8 * line_cal[row] - comp[8 * row + col]) & 0xFFFF for col in range(8)]
        spreads.append((max(nodes) - min(nodes)) & 0xFF)
    return sum(spread - min(spreads) for spread in spreads) & 0xFF


def ref_raised(frame, palm, raised, hist):
    if frame <= 10:
        return raised, palm
    rows = [hist[r * 8:r * 8 + 8] for r in range(13)]
    anomaly = any(v == 255 for v in hist) or any(11 <= max(row) <= 59 for row in rows)
    if not anomaly:
        return 0, palm
    if palm == 0 and raised < 100:
        raised += 1
    return raised, palm


def toward_zero(a, b):
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b > 0) else -q


STATS_START = [0xA000 + k for k in range(12)]


def ref_noise(spread, palm, flag3, raised, peak, flags, frame, quiet, thr, diff):
    image = list(diff)
    neg_sum = s16(sum(v for v in image if v < -40))
    pos_sum = sum(v for v in image if v > 40) & 0xFFFF
    over30 = sum(v > 30 for v in image)
    block = list(STATS_START)
    block[7] = neg_sum & 0xFFFF
    block[8] = pos_sum
    state = {"feed": 0xFFFF, "delays": 0, "units": 0, "delay_feed": 0}

    def result():
        return [palm, raised, peak, flags, quiet, state["feed"], state["delays"], state["units"],
                state["delay_feed"], *block, *image]

    magnitude = -neg_sum
    if spread > 25:
        if neg_sum < -500 and magnitude > pos_sum:
            flags |= 1
            state.update(feed=0, delays=1, units=5000, delay_feed=0)
            peak = 6000
            return result()
        if neg_sum < -200 and magnitude > peak:
            peak = magnitude
    elif magnitude > pos_sum and neg_sum < -400:
        peak = 6000
    elif neg_sum < -200 and magnitude > peak:
        peak = magnitude
    if raised > 20 and palm == 0 and flag3 == 0 and pos_sum < 600:
        flags |= 1
        peak = 6000
        raised = 0
        return result()
    if over30 > 30 and not (flags & 8) and frame > 100:
        if palm < 10:
            palm = 60
    elif over30 > 10 and palm != 0 and palm < 10:
        palm = 60
    if palm:
        palm -= 1
    for row in range(13):
        cells = image[8 * row:8 * row + 8]
        total = 0
        for v in cells:
            total = s16(total + v)
        avg = toward_zero(total, 8)
        if max(cells) > 60:
            quiet = 0
        for col, v in enumerate(cells):
            if avg > 0:
                if v >= avg:
                    if flag3:
                        v -= avg
                    elif v < 60:
                        v -= toward_zero(avg, 2)
                elif v > 0:
                    v = 1
            elif v <= avg:
                v -= avg
            elif v < 0:
                v = -1
            image[8 * row + col] = s16(v)
    block[3] = thr
    block[4] = spread
    block[5] = palm
    block[6] = flag3
    block[9] = frame & 0xFFFF
    block[10] = frame >> 16
    block[11] = peak
    return result()


def ref_prox(pin, keys, port, state, hold, cands, diff):
    if state == 0:
        return [state, hold, port, 0, 0, 0]
    count = sum(1 for d in diff[:26 if keys else 34] if d >= 10)
    pulse = False
    if count >= 10 or (count >= 6 and state & 0x7F) or cands > 1:
        pulse = state == 0x80
        state, hold = 0x81, 20
    elif hold:
        hold -= 1
    else:
        pulse = state == 0x81
        state = 0x80
    if pulse:
        return [state, hold, port | (1 << pin), 1, 40, port & ~(1 << pin) & 0xFF]
    return [state, hold, port, 0, 0, 0]


VENDOR_EDGE_OFFSETS = (10, 0xF6, 10, 0xF6)


PUBLISH_FIELDS = ("pin", "mode", "port", "hook", "recal", "sent", "quiet", "touches", "key_report", "keys",
                  "key_state", "gesture", "palm", "report0", "ack")
ACK_WAIT_PASSES = 37500


def publish_case(**kw):
    c = dict(pin=2, mode=0, port=0x0F, hook=0, recal=0, sent=0, quiet=0, touches=1, key_report=6, keys=0,
             key_state=0, gesture=0, palm=0, report0=0, ack=0, mode_after=None)
    c.update(kw)
    return c


def publish_mode_after(c):
    return c["mode"] if c["mode_after"] is None else c["mode_after"]


def publish_wanted(c):
    key_event = c["keys"] >= c["key_report"] and c["key_state"] & 0x80
    return bool((c["touches"] or key_event) and c["gesture"] == 0)


def publish_waits(c):
    return (not (c["mode"] and c["hook"]) and publish_wanted(c)
            and not (c["palm"] and publish_mode_after(c) == 0))


def ref_publish(c):
    bit = 1 << c["pin"]
    port, recal, sent = c["port"], c["recal"], c["sent"]
    report = [c["report0"], 0x22, 0x33, 0x44, 0x55, 0x66, 0x77]
    hook_calls = 1 if c["mode"] else 0
    pulse = [0, 0, 0]
    build = [0, 0, 0, 0, 0]
    base, accesses, order = 0x1234, 0, 0
    after = publish_mode_after(c)
    signal = lambda p: p & ~bit & 0xFF if after == 0 else p | bit

    def write(index, value):
        nonlocal order
        if report[index] != value:
            report[index] = value
            order = order * 10 + index + 1

    if not (c["mode"] and c["hook"]):
        if publish_wanted(c):
            sent = 0x55
            if c["palm"] and after == 0:
                if c["palm"] in (59, 1):
                    for index, value in enumerate((0xAB, 0, 0, 0, 0, 0, 0xAB)):
                        write(index, value)
                    pulse = [1, 100, port & ~bit & 0xFF]
                    port |= bit
                    accesses = 7
            else:
                if report[0] == 0xAB:
                    passes = 1
                elif 0 < c["ack"] <= ACK_WAIT_PASSES:
                    passes = c["ack"]
                    report[0] = 0xAB
                else:
                    passes = ACK_WAIT_PASSES
                accesses = passes
                base = 0x20000010
                build = [1, 0x20000010, port, 0x55, passes]
                port = signal(port)
        elif recal == 0x55 or (sent == 0x55 and c["quiet"] == 6):
            recal = sent = 0
            for index, value in ((0, 0), (6, 0xAB), (5, 0)):
                write(index, value)
            port = signal(port)
            accesses = 3
    return [port, recal, sent, *report, hook_calls, *pulse, *build, base, accesses, order]


def s8(value):
    value &= 0xFF
    return value - 0x100 if value >> 7 else value


def ref_edge(offsets, axis, peak, inner, row, col):
    ratio = min(toward_zero(abs(inner) << 7, peak) if peak else 0, 127)
    far = (row if axis else col) != 0
    position = (256 - ratio if far else ratio) + s8(offsets[2 * axis + far])
    return max(0, min(256, position))


SLOT_BYTES = 36
SLOTS = 6
SCRATCH = 84
SCALARS = ("mode", "cand_count", "touch_count", "young_limit", "no_cand", "gesture_state", "tick_period", "quiet",
           "period_hold")
VENDOR_TRACK_CFG = {0x0B: 6, 0x1B: 40, 0x1C: 150, 0x2D: 5, 0x6A: 12, 0x8D: 20, 0xA0: 480 & 0xFF, 0xA1: 480 >> 8,
                    0xA2: 480 & 0xFF, 0xA3: 480 >> 8, 0xAE: 64, 0xAF: 0, 0x1F8: 0xFF, 0x1F9: 0xFF, 0x1FA: 0,
                    0x1FB: 0x80}


class Track:
    def __init__(self, cfg=None, **scalars):
        self.cfg = dict(VENDOR_TRACK_CFG if cfg is None else cfg)
        self.v = {name: 0 for name in SCALARS}
        self.v["young_limit"] = 1
        self.v.update(scalars)
        self.slots = bytearray([0x0F if k % SLOT_BYTES == 0 else 0 for k in range(SLOTS * SLOT_BYTES)])
        self.cands = bytearray(36)
        self.scratch = bytearray(SCRATCH)
        self.script = {"cost": 0, "live": 0, "s2c": [0xFF] * 6, "c2s": [0xFF] * 6, "dx": 0, "dy": 0, "gesture": 0}
        self.calls = []

    def copy(self):
        other = Track(self.cfg, **self.v)
        other.slots, other.cands, other.scratch = bytearray(self.slots), bytearray(self.cands), bytearray(self.scratch)
        other.script = dict(self.script, s2c=list(self.script["s2c"]), c2s=list(self.script["c2s"]))
        return other

    def c8(self, offset):
        return self.cfg.get(offset, 0)

    def c16(self, offset):
        return self.c8(offset) | self.c8(offset + 1) << 8

    def b(self, s, field):
        return self.slots[s * SLOT_BYTES + field]

    def set_b(self, s, field, value):
        self.slots[s * SLOT_BYTES + field] = value & 0xFF

    def w(self, s, field):
        return s16(self.slots[s * SLOT_BYTES + field] | self.slots[s * SLOT_BYTES + field + 1] << 8)

    def set_w(self, s, field, value):
        self.set_b(s, field, value)
        self.set_b(s, field + 1, (value & 0xFFFF) >> 8)

    def slot(self, s, **fields):
        offsets = {"id": (0, 1), "flags": (1, 1), "state": (2, 1), "age": (3, 1), "col": (4, 1), "row": (5, 1),
                   "at_down": (6, 1), "hold": (7, 1), "db": (8, 1), "x": (0x0E, 2), "y": (0x10, 2),
                   "vx": (0x14, 2), "vy": (0x16, 2)}
        for name, value in fields.items():
            offset, size = offsets[name]
            (self.set_w if size == 2 else self.set_b)(s, offset, value)
        return self

    def cand(self, j, x, y, amp=100):
        self.cands[6 * j:6 * j + 6] = bytes([x & 0xFF, x >> 8 & 0xFF, y & 0xFF, y >> 8 & 0xFF, amp & 0xFF, amp >> 8])
        return self

    def cx(self, j):
        return self.cands[6 * j] | self.cands[6 * j + 1] << 8

    def cy(self, j):
        return self.cands[6 * j + 2] | self.cands[6 * j + 3] << 8

    def line(self, function, a=0, b=0):
        cfg = sorted(self.cfg.items())
        sc = self.script
        values = [function, a, b, len(cfg), *[x for pair in cfg for x in pair], *[self.v[n] for n in SCALARS],
                  *self.slots, *self.cands, *self.scratch, sc["cost"], sc["live"], *sc["s2c"], *sc["c2s"],
                  sc["dx"], sc["dy"], sc["gesture"]]
        return "trk " + " ".join(str(v) for v in values)

    def result(self, ret=0):
        flat = [ret, *[self.v[n] for n in SCALARS], *self.slots, *self.scratch, len(self.calls)]
        for call in self.calls:
            flat += list(call)
        return flat

    def load(self, out):
        state = self.copy()
        state.v = dict(zip(SCALARS, out[1:10]))
        state.slots = bytearray(out[10:10 + SLOTS * SLOT_BYTES])
        state.scratch = bytearray(out[10 + SLOTS * SLOT_BYTES:10 + SLOTS * SLOT_BYTES + SCRATCH])
        state.calls = []
        return state


def ref_rule(st, s, j):
    if s == 0xFF:
        return 0
    speed = abs(st.w(s, 0x14)) + abs(st.w(s, 0x16))
    if speed >= 0xFFFF:
        speed = 0
    d = abs(st.cx(j) - st.w(s, 0x0E)) + abs(st.cy(j) - st.w(s, 0x10))
    step = st.c8(0x1C)
    if d < step:
        return 1
    if st.b(s, 6) == 1:
        if st.b(s, 7) < st.c8(0x2D) - 1:
            return 0
        if speed <= st.c8(0x1B) and st.b(s, 3) <= st.c8(0x8D) and st.b(s, 3) >= 10:
            return 0
        if d >= 2 * step and st.c8(0x8D) >= st.v["no_cand"]:
            return 0
        return int(d < 4 * step)
    return int(d < 8 * step)


def ref_post(st):
    n = st.c8(0x0B)
    young = st.v["young_limit"]
    for s in range(n):
        if st.b(s, 0) == 0x0F:
            continue
        h = st.b(s, 7)
        if not h & 0x80:
            if h == 2:
                ox, oy = st.w(s, 0x0E), st.w(s, 0x10)
                st.calls.append((4, s, 9, 0, 0))
                st.set_w(s, 0x0E, ox + st.script["dx"])
                st.set_w(s, 0x10, oy + st.script["dy"])
                moved = s16(s16(abs(st.w(s, 0x0E) - ox)) + abs(st.w(s, 0x10) - oy))
                if st.c16(0xAE) >> 2 > moved:
                    st.set_w(s, 0x0E, ox)
                    st.set_w(s, 0x10, oy)
            elif st.v["touch_count"] < 2:
                st.set_b(s, 2, 0x20)
            st.set_b(s, 4, 0xFF)
            st.set_b(s, 5, 0xFF)
            if st.b(s, 3) <= young:
                st.set_b(s, 7, 0)
        h = st.b(s, 7) & 0x7F
        if h:
            h -= 1
        st.set_b(s, 7, h)
        if h == 0:
            st.set_b(s, 1, st.b(s, 1) & ~3)
            st.set_b(s, 2, 0)
    st.v["touch_count"] = 0
    reportable = lambda s: st.b(s, 0) < n and (st.b(s, 3) & 0x7F) > young
    for s in range(n):
        if reportable(s) and st.b(s, 2) != 0x20:
            break
        st.set_b(s, 2, 0)
    else:
        return st
    for s in range(n):
        st.set_b(s, 2, 0)
        if reportable(s):
            st.set_b(s, 2, 1)
            st.v["touch_count"] = (st.v["touch_count"] + 1) & 0xFF
            for field, limit in ((0x0E, st.c16(0xA0)), (0x10, st.c16(0xA2))):
                if st.w(s, field) < 0:
                    st.set_w(s, field, 0)
                elif st.w(s, field) > limit:
                    st.set_w(s, field, limit)
    return st


def ref_tracker(st):
    if st.v["mode"] == 5:
        return st
    n = st.c8(0x0B)
    for s in range(n):
        st.scratch[s] = 0xFF
        if st.b(s, 7) == 0:
            st.set_b(s, 0, 0x0F)
    count = st.v["cand_count"]
    if count:
        st.calls.append((1, 12, 0, 0, 0))
        st.scratch[0:6] = bytes(st.script["s2c"])
        m = st.script["cost"] & 0xFF
        if m == 0:
            for j in range(count):
                st.calls.append((3, 1, 0xFF, j, 0))
        elif m == 1:
            s = st.scratch[0]
            st.calls.append((3, 1 - ref_rule(st, s, 0), s, 0, 0))
        else:
            st.calls.append((2, 12, 6, st.script["live"], count))
            st.scratch[6:12] = bytes(st.script["c2s"])
            for j in range(count):
                c = st.scratch[6 + j]
                s = 0xFF if c == 0xFF else st.scratch[c]
                st.calls.append((3, 1 - ref_rule(st, s, j), s, j, 0))
    ref_post(st)
    if count == 0 and st.v["no_cand"] < 1000:
        st.v["no_cand"] += 1
    if st.v["touch_count"] and not any(st.b(s, 2) == 1 and st.b(s, 1) == 3 for s in range(n)):
        st.v["no_cand"] = 0
    return st


def ref_gesture_post(st):
    if st.v["gesture_state"] == 0:
        return st
    mask = st.c16(0x1F8) | st.c16(0x1FA) << 16
    if mask == 0:
        return st
    st.calls.append((5, 0, 0, 0, 0))
    code = st.script["gesture"] & 0xFF
    if code == 0xFF:
        st.v["tick_period"] = st.c8(0x6A)
        st.v["period_hold"] = 2
        st.v["quiet"] = 0
        for s in range(st.c8(0x0B)):
            st.set_b(s, 0, 0x0F)
    elif code not in (0, 0xFE) and code <= 32 and mask >> (code - 1) & 1:
        st.v["gesture_state"] = 0
    return st


def random_track(rng, slots=None):
    cfg = dict(VENDOR_TRACK_CFG)
    cfg[0x0B] = rng.choice((6, 6, 6, 1, 3, 0)) if slots is None else slots
    cfg[0xAE] = rng.choice((64, 0, 3, 4, 255))
    cfg[0xAF] = rng.choice((0, 0, 1))
    cfg[0xA0], cfg[0xA2] = rng.choice((480 & 0xFF, 0, 100)), rng.choice((480 & 0xFF, 0, 100))
    cfg[0xA1], cfg[0xA3] = rng.choice((1, 1, 0, 0x7F, 0x80, 0xFF)), rng.choice((1, 1, 0, 0x7F, 0x80, 0xFF))
    st = Track(cfg, mode=rng.choice((0, 0, 1, 2, 5)), cand_count=rng.randrange(7), touch_count=rng.choice((0, 1, 2, 3)),
               young_limit=rng.choice((1, 1, 0, 2, 3)), no_cand=rng.choice((0, 20, 21, 999, 1000, 1001)),
               gesture_state=rng.choice((0, 1)), tick_period=9, quiet=rng.randrange(256),
               period_hold=rng.randrange(3))
    for s in range(SLOTS):
        st.slot(s, id=rng.choice((s, s, 0x0F, 0x0E, 7)), flags=rng.choice((3, 0, 1)), state=rng.choice((0, 1, 0x20)),
                age=rng.choice((0, 1, 2, 3, 10, 20, 21, 127, 0x81)), col=rng.randrange(256), row=rng.randrange(256),
                at_down=rng.choice((0, 1, 2)), hold=rng.choice((0, 1, 2, 3, 4, 5, 0x82, 0x85, 0x80)),
                x=rng.choice((0, 240, 480, 481, -1, -32768, rng.randrange(-600, 600))),
                y=rng.choice((0, 240, 480, 481, -1, 32767, rng.randrange(-600, 600))),
                vx=rng.choice((0, 20, -20, 40, -32768, 32767)), vy=rng.choice((0, 20, -21, 32767, -32768)))
    for j in range(6):
        st.cand(j, rng.choice((0, 480, 65535, rng.randrange(600))), rng.choice((0, 480, rng.randrange(600))))
    st.scratch = bytearray(rng.getrandbits(8) for _ in range(SCRATCH))
    st.script = {"cost": rng.choice((0, 1, 2, 3, 6, 0x102)), "live": rng.randrange(7),
                 "s2c": [rng.choice((0, 1, 2, 3, 4, 5, 0xFF)) for _ in range(6)],
                 "c2s": [rng.choice((0, 1, 2, 3, 4, 5, 0xFF)) for _ in range(6)],
                 "dx": rng.choice((0, 3, 15, 16, 17, -16, 100)), "dy": rng.choice((0, -1, 1, 8, -100)),
                 "gesture": rng.choice((0, 0xFE, 0xFF, 1, 16, 17, 31, 32, 33, 0x1FF))}
    return st


I2C_WINDOW = 0x20000010
I2C_SENTINEL = 0xFFFF
I2C_CAP = 0x51
I2C_WINDOW_SIZE = 0x200


def flash_byte(address):
    return (address * 7 + 3) & 0xFF


class I2c:
    def __init__(self, flags=0, base=I2C_WINDOW, index=0, count=0, frame_counter=0, tick=0, control=0x80,
                 window=None):
        self.flags, self.base, self.index, self.count = flags, base, index, count
        self.frame_counter, self.tick, self.control = frame_counter, tick, control
        self.window = bytearray(window if window is not None else bytes(k & 0xFF for k in range(I2C_WINDOW_SIZE)))
        self.flash = {}
        self.calls = []
        self.rows = []

    def line(self, events):
        head = [self.flags, self.base, self.index, self.count, self.frame_counter, self.tick, self.window[0x5C],
                self.control]
        flat = [v for event in events for v in event]
        return " ".join(map(str, ["i2c", *self.window, *head, len(events), *flat]))

    def read8(self, address):
        if I2C_WINDOW <= address < I2C_WINDOW + I2C_WINDOW_SIZE:
            return self.window[address - I2C_WINDOW]
        assert address < 0x2000, hex(address)
        return self.flash.get(address, flash_byte(address))

    def write8(self, address, value):
        if I2C_WINDOW <= address < I2C_WINDOW + I2C_WINDOW_SIZE:
            self.window[address - I2C_WINDOW] = value & 0xFF
        else:
            assert address < 0x2000, hex(address)
            self.flash[address] = value & 0xFF

    def advance(self, nxt):
        self.index = I2C_SENTINEL if nxt >= I2C_CAP else nxt

    def send(self):
        if self.index == I2C_SENTINEL:
            self.data = 0xA5
        else:
            self.data = self.read8(self.base + self.index)
            self.advance(self.index + 1)
        self.event = 0x14

    def decode(self, reg):
        if (reg - 0xD100) & U32 <= 0x20:
            self.calls.append((1, reg & 0xFF, self.tick))
            if reg == 0xD10E:
                self.calls.append((2, 1, self.tick))
                self.tick = 24
                self.window[0x5C] = 1
        elif reg == 0xD040:
            self.index = 0x40
            block = self.frame_counter.to_bytes(4, "big")
            self.window[0x40:0x44] = block
            check = sum(block) + 0xA5
            self.window[0x44], self.window[0x45] = (check >> 8) & 0xFF, check & 0xFF
        elif (reg - 0xD1F0) & U32 <= 0x23:
            self.index, self.base = reg - 0xD1F0, 0x1DE0
        elif (reg - 0xD220) & U32 <= 0x20:
            self.index, self.base = reg - 0xD220, 0x1DC0
        elif (reg - 0xD000) & U32 <= 0x50:
            self.index = reg - 0xD000
        else:
            self.index = I2C_SENTINEL

    def received(self):
        if self.count >= 2:
            if self.index != I2C_SENTINEL:
                self.write8(self.base + self.index, self.data)
                self.advance(self.index + 1)
        elif self.count == 0:
            self.base, self.index = I2C_WINDOW, self.data
        else:
            self.decode(((self.index << 8) + self.data) & 0xFFFF)
        self.count = (self.count + 1) & 0xFF
        self.event = 0x10

    def step(self, status, data):
        self.event, self.data = status, data
        if self.flags & 0x40:
            self.flags |= 0x80
            self.control &= ~0x80 & 0xFFFF
        else:
            kind = status & 0xCF
            if kind == 1:
                self.received()
            elif kind == 5:
                self.send()
            elif kind == 9:
                self.count = 0
                if data & 1:
                    self.send()
                else:
                    self.event = 0x10
            else:
                self.event = 0
        self.rows.append([self.event, self.data, self.base, self.index, self.count, self.flags, self.control])

    def run(self, events):
        for status, data in events:
            self.step(status, data)
        out = [v for row in self.rows for v in row] + [self.tick, self.window[0x5C], *self.window, len(self.calls)]
        return out + [v for call in self.calls for v in call]


def write(*data, address=0x2A):
    return [(9, address << 1)] + [(1, d) for d in data]


def read(n, address=0x2A):
    return [(9, (address << 1) | 1)] + [(5, 0)] * (n - 1)


def random_i2c(rng):
    state = I2c(flags=rng.choice((0, 0, 0, 0x40, 0x41, 0x80)), base=rng.choice((I2C_WINDOW, 0x1DE0, 0x1DC0)),
                index=rng.choice((0, 0x10, 0x50, 0x51, 0xFF, I2C_SENTINEL)), count=rng.choice((0, 1, 2, 255)),
                frame_counter=rng.getrandbits(32), tick=rng.randrange(256), control=rng.choice((0x80, 0x81, 0)),
                window=bytes(rng.getrandbits(8) for _ in range(I2C_WINDOW_SIZE)))
    events = []
    for _ in range(rng.randrange(1, 6)):
        kind = rng.randrange(4)
        if kind == 0:
            reg = rng.choice((0xD000, 0xD040, 0xD050, 0xD051, 0xD10E, 0xD100, 0xD120, 0xD121, 0xD0FF, 0xD1EF,
                              0xD1F0, 0xD213, 0xD214, 0xD220, 0xD240, 0xD241, 0xA003, rng.randrange(0x10000)))
            high = rng.choice((0, 0, 0x100))
            low = rng.choice((0, 0, 0x100, 0x8000))
            events += write((reg >> 8) | high, (reg & 0xFF) | low,
                            *[rng.randrange(256) | rng.choice((0, 0x100, 0xFF00)) for _ in range(rng.randrange(3))])
        elif kind == 1:
            events += write(rng.randrange(256) | rng.choice((0, 0x100)))
        elif kind == 2:
            events += read(rng.randrange(1, 8))
        else:
            events.append((rng.choice((0, 2, 0x11, 0x31, 0x105, 0x15, 0x19, 0x0D, 0xFF)), rng.randrange(256)))
    return state, events


TICK_RAM = 0x20000AA0
FLAGS_RAM = 0x20000AB0
ANALOG_POWER_DOWN = 0x40001038
SYSTEM_CONTROL = 0x40000000
INT_PORT = 0x40001000
GPIO_WAKE_ARM = 0x40001006
GPIO_WAKE_CLEAR = 0x40001009
COUNTER2_RAM = 0x20000068
HALT_RAM = 0x2000006C
ACCESS, DEEP_SLEEP, WFI, FRAME_START, RECAL, STREAM, SCAN_STEP, PRESCAN, SECONDARY = range(1, 10)


def ref_irq2(mask, arm, clear, tick):
    arm &= ~mask & 0xFF
    trace = [(ACCESS, GPIO_WAKE_ARM, arm), (ACCESS, GPIO_WAKE_CLEAR, mask), (ACCESS, TICK_RAM, 1)]
    return [arm, mask, 1], trace


class Escape(Exception):
    pass


class Loop:
    def __init__(self, tick_waits=1, flags=0, wake_waits=1, pin=0, port=0, sysctl=0, apd=0, counter2=0, halt=0,
                 wfi_limit=8, mode=0, mode6_at=0):
        self.tick_waits, self.flags, self.wake_waits, self.pin, self.port = tick_waits, flags, wake_waits, pin, port
        self.sysctl, self.apd, self.counter2, self.halt, self.wfi_limit = sysctl, apd, counter2, halt, wfi_limit
        self.mode, self.mode6_at = mode, mode6_at
        self.tick = int(tick_waits == 0)
        self.phase = self.wfi_calls = self.tick_calls = self.wake_calls = self.frames = self.streams = 0
        self.mark = 0
        self.report = [0] * 4
        self.trace = []

    def sleep_line(self):
        return (f"sleep {self.tick_waits} {self.flags} {self.wake_waits} {self.pin} {self.port} {self.sysctl} "
                f"{self.apd} {self.counter2} {self.halt} {self.wfi_limit}")

    def access(self, address, value):
        self.trace.append((ACCESS, address, value))
        return value

    def snapshot(self):
        return self.port | self.flags << 8 | self.apd << 16 | (self.sysctl & 0xFF) << 24

    def wfi(self):
        self.trace.append((WFI, self.phase, self.snapshot()))
        self.wfi_calls += 1
        if self.wfi_calls > self.wfi_limit:
            raise Escape
        if self.phase == 0:
            self.tick_calls += 1
            if self.tick_calls >= self.tick_waits:
                self.tick = 1
        else:
            self.wake_calls += 1
            if self.wake_calls >= self.wake_waits:
                self.flags |= 0x10

    def deep_sleep(self):
        self.apd = self.access(ANALOG_POWER_DOWN, 1)
        self.sysctl = self.access(SYSTEM_CONTROL, self.sysctl | 8)
        self.trace.append((DEEP_SLEEP, 0, self.snapshot()))
        self.phase = 1
        self.port = self.access(INT_PORT, self.port | 1 << self.pin)
        self.flags = self.access(FLAGS_RAM, self.flags & ~0x10)
        while not self.access(FLAGS_RAM, self.flags) & 0x10:
            self.wfi()
        self.apd = self.access(ANALOG_POWER_DOWN, 0)
        self.flags = self.access(FLAGS_RAM, self.flags | 1)

    def frame_wait(self):
        while self.access(TICK_RAM, self.tick) == 0:
            self.wfi()
        if self.access(FLAGS_RAM, self.flags) & 8:
            self.deep_sleep()
        count = (self.access(COUNTER2_RAM, self.counter2) + 1) & U32
        self.counter2 = self.access(COUNTER2_RAM, count)
        self.report = list(count.to_bytes(4, "little"))
        if self.access(HALT_RAM, self.halt):
            while True:
                self.wfi()

    def run_sleep(self):
        escaped = 0
        try:
            self.frame_wait()
        except Escape:
            escaped = 1
        return [self.tick, self.flags, self.apd, self.sysctl, self.port, self.counter2, escaped, *self.report]

    def frame(self):
        self.frames += 1
        self.trace.append((FRAME_START, self.mode, self.flags & 1))
        self.tick = self.tick_calls = 0
        if self.frames == self.mode6_at:
            self.mode = 6
        self.trace.append((PRESCAN, 0, 0))
        if self.flags & 1:
            self.mark = 0x55
        self.trace.append((RECAL, self.flags & 1, self.mark))
        self.flags &= ~1
        self.mark = 0
        self.trace.append((SECONDARY, 0, 0))
        while self.tick == 0:
            self.wfi()

    def run_modes(self):
        try:
            while True:
                if self.mode == 0:
                    self.flags |= 1
                    self.frame()
                    while self.mode != 6:
                        self.frame()
                elif self.mode == 6:
                    self.streams += 1
                    self.trace.append((STREAM, self.mode, self.streams))
                    self.mode = 0
                else:
                    raise ValueError("mode_loop only leaves modes 0 and 6")
        except Escape:
            return [1, self.mode, self.flags]


def split_trace(row, fixed):
    count = row[fixed]
    body = row[fixed + 1:]
    assert len(body) == 3 * count
    return row[:fixed], [tuple(body[k:k + 3]) for k in range(0, len(body), 3)]


def random_loop(rng):
    return Loop(tick_waits=rng.choice((0, 1, 2, 5)), flags=rng.choice((0, 8, 0x18, 0x19, 0x48, rng.randrange(256))),
                wake_waits=rng.choice((1, 2, 3)), pin=rng.randrange(8), port=rng.randrange(256),
                sysctl=rng.getrandbits(32), apd=rng.randrange(2), counter2=rng.choice((0, U32, rng.getrandbits(32))),
                halt=rng.choice((0, 0, 1, 0x80)), wfi_limit=rng.choice((0, 1, 2, 4, 9)))


@needs_clang
class HostModules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.exe = Path(cls.tmp.name) / "driver"
        r = subprocess.run([CLANG, "-std=gnu11", "-O1", "-g", "-Wall", "-Wextra", "-Werror", *SANITIZE,
                            "-DHOST_TEST", "-I", str(APP / "include"), str(DRIVER), "-o", str(cls.exe)],
                           capture_output=True, text=True)
        if r.returncode:
            raise AssertionError(r.stderr)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_driver(self, lines):
        r = subprocess.run([str(self.exe)], input="\n".join(lines) + "\n", capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stderr, "")
        return [list(map(int, line.split())) for line in r.stdout.splitlines()]


    def i2c_run(self, cases):
        out = self.run_driver([state.line(events) for state, events in cases])
        results = []
        for (state, events), got in zip(cases, out):
            self.assertEqual(got, state.run(events), events)
            results.append(state)
        return results

    def test_i2c_events(self):
        ack, = self.i2c_run([(I2c(), write(0xD0, 0x00, 0xAB))])
        self.assertEqual((ack.window[0], ack.index, ack.count, ack.rows[-1][0]), (0xAB, 1, 3, 0x10))
        st, = self.i2c_run([(I2c(), write(0xD0, 0x4E) + read(5))])
        self.assertEqual([row[1] for row in st.rows[-5:]], [0x4E, 0x4F, 0x50, 0xA5, 0xA5])
        self.assertEqual([row[0] for row in st.rows[-5:]], [0x14] * 5)
        st, = self.i2c_run([(I2c(), write(0x70) + read(3))])
        self.assertEqual([row[1] for row in st.rows[-3:]], [0x70, 0xA5, 0xA5])
        st, = self.i2c_run([(I2c(frame_counter=0x01020304), write(0xD0, 0x40) + read(6))])
        self.assertEqual([row[1] for row in st.rows[-6:]], [1, 2, 3, 4, 0, 0xAF])
        st, = self.i2c_run([(I2c(), write(0xD1, 0xF0) + read(3) + write(0xD2, 0x20) + read(2))])
        self.assertEqual([row[1] for row in st.rows[3:6]], [flash_byte(0x1DE0 + k) for k in range(3)])
        self.assertEqual([row[1] for row in st.rows[-2:]], [flash_byte(0x1DC0), flash_byte(0x1DC1)])
        st, = self.i2c_run([(I2c(index=0x10, count=5), [(9, 0x54), (9, 0x54)] + read(2))])
        self.assertEqual([row[1] for row in st.rows[-2:]], [0x10, 0x11])
        st, = self.i2c_run([(I2c(), write(0xA0, 0x03, 0x77) + read(2))])
        self.assertEqual(st.index, I2C_SENTINEL)
        self.assertEqual([row[1] for row in st.rows[-2:]], [0xA5, 0xA5])
        st, = self.i2c_run([(I2c(), [(0, 7), (2, 7), (0x0D, 7), (0xFF, 7)])])
        self.assertEqual([row[0] for row in st.rows], [0, 0, 0, 0])
        st, = self.i2c_run([(I2c(), [(0x31, 0xD0), (0x101, 0x05), (0x35, 0)])])
        self.assertEqual((st.rows[0][0], st.rows[1][3], st.rows[2][1]), (0x10, 5, 5))

    def test_i2c_commands(self):
        st, = self.i2c_run([(I2c(tick=7), write(0xD1, 0x0E))])
        self.assertEqual(st.calls, [(1, 0x0E, 7), (2, 1, 7)])
        self.assertEqual((st.tick, st.window[0x5C], st.rows[-1][0], st.index, st.base), (24, 1, 0x10, 0xD1, I2C_WINDOW))
        for low in (0x00, 0x01, 0x02, 0x05, 0x06, 0x09, 0x0A, 0x20):
            st, = self.i2c_run([(I2c(tick=3), write(0xD1, low, 0x99) + read(2))])
            self.assertEqual((st.calls, st.tick, st.window[0x5C]), ([(1, low, 3)], 3, 0x5C))
            self.assertEqual((st.window[0xD1], [row[1] for row in st.rows[-2:]]), (0x99, [0xA5, 0xA5]))
        st, = self.i2c_run([(I2c(), write(0xD1, 0x21))])
        self.assertEqual(st.calls, [])
        st, = self.i2c_run([(I2c(), write(0xD0, 0x45, 0x11, 0x22))])
        self.assertEqual((st.window[0x45], st.window[0x46]), (0x11, 0x22))

    def test_i2c_sixteen_bit_data(self):
        st, = self.i2c_run([(I2c(), write(0x1AB) + read(2))])
        self.assertEqual((st.rows[1][3], st.base), (0x1AB, I2C_WINDOW))
        self.assertEqual([row[1] for row in st.rows[-2:]], [st.window[0x1AB], 0xA5])
        st, = self.i2c_run([(I2c(tick=5), write(0x1D1, 0x0E))])
        self.assertEqual((st.calls, st.tick), ([(1, 0x0E, 5), (2, 1, 5)], 24))
        st, = self.i2c_run([(I2c(), write(0x100, 0x140))])
        self.assertEqual(st.index, I2C_SENTINEL)
        st, = self.i2c_run([(I2c(), write(0xD0, 0x05, 0xFF77, 0x0166))])
        self.assertEqual((st.window[0x05], st.window[0x06]), (0x77, 0x66))

    def test_i2c_byte_count_wraps(self):
        st, = self.i2c_run([(I2c(), write(0xD0, 0x00, *([0x33] * 254), 0xD0, 0x20) + read(1))])
        self.assertEqual((st.rows[-2][3], st.rows[-2][4]), (0x20, 2))
        self.assertEqual((st.rows[-1][1], st.rows[-1][3]), (0x33, 0x21))

    def test_i2c_polled_mode(self):
        st, = self.i2c_run([(I2c(flags=0x41, control=0x81, index=3), write(0xD0, 0x00, 0x12) + read(2))])
        self.assertEqual((st.flags, st.control, st.index, st.count, st.window[0]), (0xC1, 0x01, 3, 0, 0))
        self.assertEqual([row[:2] for row in st.rows], [[9, 0x54], [1, 0xD0], [1, 0], [1, 0x12], [9, 0x55], [5, 0]])

    def test_i2c_random(self):
        rng = random.Random(8)
        self.i2c_run([random_i2c(rng) for _ in range(2000)])

    def test_signed_divide(self):
        rng = random.Random(1)
        cases = [(7, 0), (-7, 0), (0, 0), (INT_MIN, 0), (INT_MAX, 0), (INT_MIN, -1), (INT_MIN, 1), (INT_MIN, INT_MIN),
                 (INT_MAX, INT_MIN), (INT_MIN, INT_MAX), (7, 2), (-7, 2), (7, -2), (-7, -2), (1, 3), (-1, 3),
                 (0, -5), (INT_MAX, -1), (INT_MAX, 1), (INT_MAX, INT_MAX), (5, 5), (-5, 5), (255 * 3, 3)]
        cases += [(s32(rng.getrandbits(32)), s32(rng.getrandbits(rng.choice((3, 8, 16, 31, 32))))) for _ in range(3000)]
        out = self.run_driver([f"div {a & U32} {b & U32}" for a, b in cases])
        for (a, b), got in zip(cases, out):
            q, r = ref_div(a, b)
            self.assertEqual(got, [q, q, r, q, r], (a, b))
        self.assertEqual(out[0][3:], [0, 7])
        self.assertEqual(out[1][3:], [0, -7])
        self.assertEqual(out[5], [INT_MIN, INT_MIN, 0, INT_MIN, 0])

    def test_unsigned_divide(self):
        rng = random.Random(2)
        cases = [(7, 0), (0, 0), (U32, 0), (U32, 1), (U32, U32), (0, U32), (U32 - 1, U32), (2 ** 31, 2 ** 31 + 1),
                 (U32, 2 ** 31 + 1), (U32, 3), (2 ** 31, 1), (1, 2)]
        cases += [(rng.getrandbits(32), rng.getrandbits(rng.choice((2, 8, 16, 31, 32)))) for _ in range(3000)]
        out = self.run_driver([f"udiv {a} {b}" for a, b in cases])
        for (a, b), got in zip(cases, out):
            q, r = ref_udiv(a, b)
            self.assertEqual(got, [q, q, r], (a, b))

    def row_line(self, args):
        mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks = args
        return " ".join(map(str, ["row", mark, neg & 0xFFFF, filt, rows, fsr, marker, row, *samples, *ref, *h1, *h2,
                                  marks]))

    def check_rows(self, cases):
        out = self.run_driver([self.row_line(c) for c in cases])
        for args, got in zip(cases, out):
            self.assertEqual(got, ref_row(*args), args)
        return out

    def test_row_edge_cases(self):
        flat = [100] * 8
        base = dict(mark=12, neg=-12, filt=2, rows=13, fsr=10, marker=0, row=0, samples=flat, ref=flat, h1=flat,
                    h2=flat, marks=0)

        def case(**kw):
            d = dict(base, **kw)
            return tuple(d[k] for k in ("mark", "neg", "filt", "rows", "fsr", "marker", "row", "samples", "ref",
                                        "h1", "h2", "marks"))

        touch = [100] * 7 + [76]
        raised = [100] * 7 + [112]
        cases = [
            case(),
            case(row=0, samples=touch),
            case(row=12, samples=touch),
            case(row=5, samples=touch),
            case(row=5, samples=[100] * 7 + [77]),
            case(row=5, samples=raised),
            case(row=5, samples=[100] * 7 + [111]),
            case(row=5, samples=raised, neg=-40),
            case(row=5, samples=[100] * 7 + [140], neg=-40),
            case(row=12, rows=13, samples=touch, marks=1 << 3),
            case(row=0, rows=1, samples=touch),
            case(row=3, rows=0, samples=touch),
            case(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], ref=[9] * 8),
            case(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], marker=0xFF),
            case(marker=0xFF, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1], h1=[255, 0, 255, 0, 1, 2, 3, 4],
                 h2=[255, 255, 0, 0, 9, 8, 7, 6]),
            case(marker=0xFF, filt=1, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1], h1=[255, 0, 255, 0, 1, 2, 3, 4],
                 h2=[255, 255, 0, 0, 9, 8, 7, 6]),
            case(marker=0xFF, filt=0, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1]),
            case(marker=0xFF, filt=3, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1]),
            case(marker=7, row=3, samples=touch),
            case(marker=3, row=3, samples=[1, 2, 3, 4, 5, 6, 7, 8], h1=[9] * 8, h2=[200] * 8),
            case(marker=2, row=3),
            case(marker=0xFF, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
            case(marker=0xFF, filt=1, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
            case(row=6, samples=[100, 100, 100, 100, 100, 100, 100, 65535]),
            case(row=6, samples=[100, 100, 100, 100, 100, 100, 100, 32868]),
            case(mark=0, row=6),
            case(mark=255, neg=0x7FFF, row=6),
        ]
        out = self.check_rows(cases)
        self.assertEqual(out[1][-1], 0b11)
        self.assertEqual(out[2][-1], 0b11 << 11)
        self.assertEqual(out[3][-1], 0b111 << 4)
        self.assertEqual(out[4][-1], 0)
        self.assertEqual(out[10][-1], 1)

    def test_row_random(self):
        rng = random.Random(3)
        cases = []
        for _ in range(1500):
            rows = rng.choice((13, 13, 13, 1, 2, 20))
            row = rng.randrange(rows)
            byte = lambda: rng.choice((rng.randrange(256), rng.randrange(90, 120)))
            samples = [rng.choice((byte(), byte(), rng.getrandbits(16))) for _ in range(8)]
            cases.append((rng.choice((12, 0, 30)), rng.choice((-12, -40, 0, 5)), rng.choice((0, 1, 2, 2, 3)), rows,
                          rng.choice((1, 2, 5, 200)), rng.choice((0, row, max(row - 1, 0), row + 1, 0xFF)), row,
                          samples, [byte() for _ in range(8)], [byte() for _ in range(8)],
                          [byte() for _ in range(8)], rng.getrandbits(13)))
        self.check_rows(cases)

    def test_afe_loader(self):
        cases = [(6, 4, 20, 10, 12, 0, 339 & 0xFF, 339 >> 8), (6, 4, 20, 10, 12, 1, 0x34, 0x12),
                 (255, 255, 255, 255, 255, 255, 255, 255), (0, 0, 0, 0, 0, 0, 0, 0)]
        out = self.run_driver(["afe " + " ".join(map(str, c)) for c in cases])
        for (lo88, lo8a, hi88, lo6e, hi6e, c9c, t_lo, t_hi), got in zip(cases, out):
            self.assertEqual(got, [(c9c << 8) | lo8a, 0x122 if c9c else 0x102, t_lo | (t_hi << 8),
                                   (hi88 << 8) | lo88, (hi6e << 8) | lo6e])
        self.assertEqual(out[0], [0x0004, 0x102, 339, 0x1406, 0x0C0A])

    def test_int_release(self):
        modes = (0, 1, 2, 3, 6, 7, 0xA)
        cases = [(pin, mode, port) for pin in (2, 0, 7) for mode in modes for port in (0x00, 0xFF, 0x5A)]
        out = self.run_driver([f"release {pin} {mode} {port}" for pin, mode, port in cases])
        for (pin, mode, port), got in zip(cases, out):
            expected = port | (1 << pin) if mode == 0 else port & ~(1 << pin) & 0xFF if mode == 2 else port
            self.assertEqual(got, [expected], (pin, mode, port))

    def publish_run(self, cases):
        out = self.run_driver(["publish " + " ".join(str(c[k]) for k in PUBLISH_FIELDS) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, ref_publish(c), c)
        return out

    def test_publish_gate_and_release(self):
        cases = []
        gates = ((0, 6, 0, 0, 0), (1, 6, 0, 0, 0), (0, 6, 6, 0x80, 0), (0, 6, 5, 0x80, 0), (0, 6, 6, 0x7F, 0),
                 (3, 6, 0, 0, 1), (0, 6, 6, 0x80, 1), (0, 0, 0, 0x80, 0), (0, 0, 0, 0, 0), (2, 0, 0, 0, 0))
        for mode in (0, 1, 2, 3, 7, 0xC):
            for hook in (0, 1):
                for recal, sent, quiet in ((0x55, 0, 0), (0, 0x55, 6), (0, 0x55, 5), (0, 0, 6), (0x54, 0x55, 7),
                                           (0x55, 0x55, 6)):
                    for touches, key_report, keys, key_state, gesture in gates:
                        cases.append(publish_case(mode=mode, hook=hook, recal=recal, sent=sent, quiet=quiet,
                                                  touches=touches, key_report=key_report, keys=keys,
                                                  key_state=key_state, gesture=gesture, report0=0xAB))
        out = self.publish_run(cases)
        wanted = [k for k, c in enumerate(cases) if publish_wanted(c) and not (c["mode"] and c["hook"])]
        self.assertTrue(wanted)
        self.assertTrue(all(out[k][2] == 0x55 and out[k][14] == 1 for k in wanted))

    def test_publish_report(self):
        case = publish_case
        out = self.publish_run([
            case(report0=0xAB),
            case(report0=0, ack=1),
            case(report0=0, ack=2),
            case(report0=0, ack=37499),
            case(report0=0, ack=37500),
            case(report0=0, ack=37501),
            case(report0=0x06, ack=0),
            case(mode=2, port=0x00, report0=0xAB),
            case(mode=7, port=0x00, report0=0, ack=3),
            case(mode=0xC, port=0x00, report0=0xAB),
            case(mode=1, hook=1, report0=0),
            case(mode=3, hook=1, report0=0),
            case(mode=4, hook=0, report0=0xAB),
            case(touches=0, key_report=6, keys=6, key_state=0x80, report0=0xAB),
            case(touches=0, key_report=0, keys=0, key_state=0x80, report0=0xAB),
            case(touches=0, key_report=0, keys=0, key_state=0x7F, recal=0x55, report0=0xAB),
            case(gesture=1, sent=0x55, quiet=6, report0=0xAB),
            case(touches=0, sent=0, recal=0x55, report0=0),
        ])
        built = lambda row: row[14:19]
        self.assertEqual(out[0][:10], [0x0F & ~4, 0, 0x55, 0xAB, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77])
        self.assertEqual(built(out[0]), [1, 0x20000010, 0x0F, 0x55, 1])
        self.assertEqual(out[0][19], 0x20000010)
        self.assertEqual([built(row)[4] for row in out[1:7]], [1, 2, 37499, 37500, 37500, 37500])
        self.assertEqual([row[3] for row in out[1:7]], [0xAB, 0xAB, 0xAB, 0xAB, 0, 0x06])
        self.assertEqual(out[7][0], 0x04)
        self.assertEqual(out[8][0], 0x04)
        self.assertEqual(out[9][0], 0x04)
        self.assertEqual(built(out[10])[0] + built(out[11])[0], 0)
        self.assertEqual(out[11][:3], [0x0F, 0, 0])
        self.assertEqual(built(out[12])[0], 1)
        self.assertEqual(built(out[13])[0], 1)
        self.assertEqual(built(out[14])[0], 1)
        self.assertEqual(out[15][1:3], [0, 0])
        self.assertEqual(out[16][1:4], [0, 0, 0])
        self.assertEqual(out[17][1:10], [0, 0, 0, 0x22, 0x33, 0x44, 0x55, 0, 0xAB])
        self.assertEqual([out[15][21], out[17][21]], [176, 76])
        self.assertEqual(out[0][21], 0)

    def test_publish_palm(self):
        case = publish_case
        palms = (0, 1, 2, 30, 58, 59, 60, 255)
        cases = [case(palm=p, report0=0xAB) for p in palms]
        cases += [case(mode=m, palm=p, report0=0xAB) for m in (2, 7, 0xC) for p in (1, 59, 30)]
        cases += [case(palm=59, pin=p, port=port) for p in (0, 2, 7) for port in (0x00, 0xFF, 0x5A)]
        cases += [case(palm=1, touches=0, key_report=0, key_state=0x80), case(palm=59, gesture=1, sent=0x55, quiet=6)]
        out = self.publish_run(cases)
        pulse = lambda row: row[11:14]
        for p, row in zip(palms, out):
            if p in (1, 59):
                self.assertEqual(row[:10], [0x0F, 0, 0x55, 0xAB, 0, 0, 0, 0, 0, 0xAB])
                self.assertEqual(pulse(row), [1, 100, 0x0B])
                self.assertEqual(row[21], 234567)
            elif p:
                self.assertEqual(row[:10], [0x0F, 0, 0x55, 0xAB, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77])
                self.assertEqual(pulse(row), [0, 0, 0])
            self.assertEqual(row[14], 0 if p else 1)
        for row in out[len(palms):len(palms) + 9]:
            self.assertEqual((row[11], row[14]), (0, 1))

    def test_publish_random(self):
        rng = random.Random(9)
        cases = []
        for _ in range(3000):
            c = publish_case(pin=rng.choice((0, 2, 7)), mode=rng.choice((0, 0, 0, 1, 2, 3, 7, 0xC)),
                             port=rng.getrandbits(8), hook=rng.choice((0, 0, 1, 2)),
                             recal=rng.choice((0, 0x55, 0x54)), sent=rng.choice((0, 0x55, 0xFF)),
                             quiet=rng.choice((0, 5, 6, 7)), touches=rng.choice((0, 0, 1, 3)),
                             key_report=rng.choice((0, 6, 255)), keys=rng.choice((0, 5, 6, 255)),
                             key_state=rng.choice((0, 0x80, 0x7F, 0xFF)), gesture=rng.choice((0, 0, 0, 1)),
                             palm=rng.choice((0, 0, 0, 1, 59, 2, 58, 60)), report0=rng.choice((0, 0xAB, 6)),
                             ack=0)
            if publish_waits(c):
                c["ack"] = rng.choice((0, 1, 2, rng.randrange(1, 37500), 37500, 37501))
            cases.append(c)
        self.publish_run(cases)

    def test_row_spread(self):
        rng = random.Random(4)
        cases = [([0] * 13, [0] * 104), ([255] * 13, [0] * 104), ([0] * 13, [255] * 104),
                 ([0] * 13, [0, 255] * 52), ([255] * 13, [255, 0] * 52),
                 ([20] * 13, [r * 3 + c for r in range(13) for c in range(8)]),
                 ([r * 19 for r in range(13)], [63 | 0xC0 * (c & 1) for r in range(13) for c in range(8)]),
                 ([40] * 13, [r * 20 for r in range(13) for c in range(8)]),
                 ([0] * 12 + [40], [0] * 96 + [0, 200, 0, 0, 0, 0, 0, 0])]
        for _ in range(500):
            cal = [rng.choice((rng.randrange(256), rng.randrange(15, 30))) for _ in range(13)]
            comp = [rng.choice((rng.randrange(256), rng.randrange(64), rng.randrange(20, 40))) for _ in range(104)]
            cases.append((cal, comp))
        out = self.run_driver(["spread " + " ".join(map(str, cal + comp)) for cal, comp in cases])
        for (cal, comp), got in zip(cases, out):
            self.assertEqual(got, [ref_spread(cal, comp)], (cal, comp))
        self.assertEqual(out[0], [0])
        self.assertEqual(out[3], [0])
        self.assertEqual(out[4], [0])
        self.assertEqual(out[5], [0])
        self.assertEqual(out[8], [200])
        wrap = self.run_driver(["spread " + " ".join(map(str, [2] * 13 + [26] + [11] * 7 + [16] * 96))])
        self.assertEqual(wrap, [[241]])

    def test_raised_map_counter(self):
        rng = random.Random(5)
        flat = [180] * 104
        low_row = [180] * 40 + [11, 59, 3, 0, 20, 30, 40, 50] + [180] * 56
        cases = [(10, 0, 5, [255] * 104), (11, 0, 5, [255] * 104), (11, 0, 5, flat), (11, 0, 100, [255] + flat[1:]),
                 (11, 0, 99, [255] + flat[1:]), (11, 3, 7, [255] + flat[1:]), (11, 3, 7, flat), (2 ** 32 - 1, 0, 0, low_row),
                 (11, 0, 0, [180] * 40 + [60] * 8 + [180] * 56), (11, 0, 0, [180] * 40 + [10] * 8 + [180] * 56),
                 (11, 0, 0, [180] * 40 + [0] * 8 + [180] * 56), (11, 0, 0, [180] * 96 + [59] * 8),
                 (11, 0, 0, [254] * 104), (0, 0, 9, flat), (11, 0, 255, [255] * 104)]
        for _ in range(500):
            hist = [rng.choice((180, 180, 180, rng.randrange(256), rng.randrange(8, 62))) for _ in range(104)]
            if rng.random() < 0.5:
                hist = [rng.randrange(60, 255) for _ in range(104)]
            cases.append((rng.choice((0, 10, 11, 500)), rng.choice((0, 0, 1, 60)), rng.choice((0, 20, 99, 100, 255)),
                          hist))
        out = self.run_driver(["raised " + " ".join(map(str, [f, p, r, *h])) for f, p, r, h in cases])
        for args, got in zip(cases, out):
            self.assertEqual(got, list(ref_raised(*args)), args[:3])
        self.assertEqual([o[0] for o in out[:9]], [5, 6, 0, 100, 100, 7, 0, 1, 0])

    def noise_line(self, c):
        *head, diff = c
        return " ".join(map(str, ["noise", *head, *[d & 0xFFFF for d in diff]]))

    def check_noise(self, cases):
        out = self.run_driver([self.noise_line(c) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, ref_noise(*c), c[:9])
        return out

    def noise_case(self, **kw):
        d = dict(spread=0, palm=0, flag3=0, raised=0, peak=1000, flags=0, frame=500, quiet=9, thr=37, diff=[0] * 104)
        d.update(kw)
        return tuple(d[k] for k in ("spread", "palm", "flag3", "raised", "peak", "flags", "frame", "quiet", "thr",
                                    "diff"))

    def test_noise_stat_cm_edges(self):
        case = self.noise_case
        palm = [50] * 32 + [0] * 72
        cases = [
            case(),
            case(spread=26, diff=[-100] * 8 + [0] * 96),
            case(spread=25, diff=[-100] * 8 + [0] * 96),
            case(spread=26, diff=[-100] * 5 + [0] * 99),
            case(spread=26, diff=[-100] * 5 + [100] * 6 + [0] * 93),
            case(spread=26, diff=[-41] * 5 + [0] * 99, peak=100),
            case(diff=[-41] * 10 + [0] * 94),
            case(diff=[-41] * 10 + [41] * 10 + [0] * 84),
            case(diff=[-50] * 5 + [0] * 99, peak=100),
            case(diff=[-50] * 5 + [0] * 99, peak=250),
            case(raised=21),
            case(raised=20),
            case(raised=21, palm=1),
            case(raised=21, flag3=1),
            case(raised=21, diff=[100] * 6 + [0] * 98),
            case(raised=21, diff=[100] * 5 + [99] + [0] * 98),
            case(diff=palm),
            case(diff=palm, frame=100),
            case(diff=palm, flags=8),
            case(diff=palm, palm=9),
            case(diff=palm, palm=10),
            case(diff=[50] * 11 + [0] * 93, palm=5),
            case(diff=[50] * 11 + [0] * 93, palm=0),
            case(diff=[50] * 10 + [0] * 94, palm=5),
            case(palm=1),
            case(diff=[61] + [0] * 103, quiet=7),
            case(diff=[60] + [0] * 103, quiet=7),
            case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96),
            case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96, flag3=1),
            case(diff=[-20, -30, -5, -9, 4, 0, -1, 3] + [0] * 96),
            case(diff=[-7, -1, 0, 0, 0, 0, 0, 0] + [-9, 1, 0, 0, 0, 0, 0, 0] + [0] * 88),
            case(diff=[255] * 104),
            case(diff=[-255] * 104),
            case(diff=[-510] * 104, spread=26),
            case(diff=[32767, -32768] * 52),
            case(diff=[-32768] * 104, spread=200),
            case(diff=[700] * 104),
            case(spread=255, diff=[-300] * 2 + [0] * 102, peak=65535),
            case(frame=0x12345678, thr=45, spread=7, flag3=1, palm=30),
        ]
        out = self.check_noise(cases)
        self.assertEqual(out[1][3] & 1, 1)
        self.assertEqual(out[1][6:9], [1, 5000, 0])
        self.assertEqual(out[2][2], 6000)
        self.assertEqual(out[10][3] & 1, 1)
        self.assertEqual(out[16][0], 59)
        self.assertEqual(out[17][0], 0)

    def test_noise_statistics_block(self):
        case = self.noise_case
        block = lambda row: row[9:21]
        diff = [-60] * 3 + [70] * 2 + [0] * 99
        full = self.check_noise([case(diff=diff, frame=0x00031234, thr=41, spread=7, palm=30, peak=1000)])[0]
        self.assertEqual(block(full), [0xA000, 0xA001, 0xA002, 41, 7, 29, 0, (-180) & 0xFFFF, 140, 0x1234, 3, 1000])
        uneven = self.check_noise([case(diff=[-100] * 8 + [0] * 96, spread=26, frame=0x00031234)])[0]
        self.assertEqual(block(uneven), [0xA000 + k for k in range(7)] + [(-800) & 0xFFFF, 0]
                         + [0xA009, 0xA00A, 0xA00B])
        raised = self.check_noise([case(raised=21, diff=[70] * 2 + [-45] + [0] * 101)])[0]
        self.assertEqual(block(raised), [0xA000 + k for k in range(7)] + [(-45) & 0xFFFF, 140]
                         + [0xA009, 0xA00A, 0xA00B])
        self.assertEqual(raised[2], 6000)

    def test_noise_row_sum_wraps(self):
        row = [20000, 20000, -5000, 0, 0, 0, 0, 0]
        out = self.check_noise([self.noise_case(diff=row + [0] * 96)])[0]
        self.assertEqual(out[21:29], [20000, 20000, -5000 + 3817, 0, 0, 0, 0, 0])

    def test_noise_stat_cm_random(self):
        rng = random.Random(6)
        cases = []
        for _ in range(1500):
            kind = rng.random()
            if kind < 0.4:
                diff = [rng.randrange(-12, 13) for _ in range(104)]
            elif kind < 0.7:
                diff = [rng.choice((rng.randrange(-12, 13), rng.randrange(-300, 300))) for _ in range(104)]
            elif kind < 0.9:
                diff = [rng.randrange(-80, 120) for _ in range(104)]
            else:
                diff = [s16(rng.getrandbits(16)) for _ in range(104)]
            cases.append((rng.choice((0, 25, 26, 255)), rng.choice((0, 0, 1, 9, 10, 59, 60, 255)), rng.choice((0, 0, 1)),
                          rng.choice((0, 20, 21, 100, 255)), rng.choice((0, 1000, 6000, 65535)),
                          rng.getrandbits(8), rng.choice((0, 100, 101, 65536, 2 ** 32 - 1)), rng.randrange(256),
                          rng.randrange(256), diff))
        self.check_noise(cases)

    def test_proximity(self):
        rng = random.Random(7)
        near = [10] * 10 + [0] * 94
        keep = [10] * 6 + [0] * 98
        cases = [(2, 0, 0x0F, 0, 5, 3, near), (2, 0, 0x0F, 1, 0, 0, near), (2, 0, 0x0B, 0x80, 0, 0, near),
                 (2, 0, 0x0F, 0x81, 3, 0, near), (2, 0, 0x0F, 0x80, 0, 0, keep), (2, 0, 0x0F, 0x81, 0, 0, keep),
                 (2, 0, 0x0F, 0x01, 0, 0, keep), (2, 0, 0x0F, 0x81, 5, 0, keep[:5] + [0] * 99),
                 (2, 0, 0x0F, 0x81, 0, 0, [0] * 104), (2, 0, 0x0F, 0x80, 0, 0, [0] * 104),
                 (2, 0, 0x0F, 0x01, 0, 0, [0] * 104), (2, 0, 0x0F, 0x80, 0, 2, [0] * 104),
                 (2, 0, 0x0F, 0x80, 0, 1, [0] * 104), (2, 0, 0x0F, 0x80, 0, 0, [0] * 34 + [100] * 70),
                 (2, 0, 0x0F, 0x80, 0, 0, [0] * 24 + [10] * 10 + [0] * 70),
                 (2, 1, 0x0F, 0x80, 0, 0, [0] * 24 + [10] * 10 + [0] * 70),
                 (2, 0, 0x0F, 0x80, 0, 0, [9] * 104), (7, 0, 0xFF, 0x80, 0, 0, near), (0, 0, 0x00, 0x81, 0, 0, [0] * 104),
                 (2, 0, 0x0F, 0x80, 0, 0, [-32768] * 104), (2, 0, 0x0F, 0x80, 0, 0, [32767] * 104),
                 (2, 0, 0x0F, 0x80, 255, 0, [0] * 104)]
        for _ in range(1000):
            diff = [rng.choice((0, 0, rng.randrange(5, 15), s16(rng.getrandbits(16)))) for _ in range(104)]
            cases.append((rng.choice((2, 0, 7)), rng.choice((0, 0, 3)), rng.getrandbits(8),
                          rng.choice((0, 1, 0x80, 0x81, 0x7F, 0xFF)), rng.choice((0, 1, 20, 255)),
                          rng.choice((0, 1, 2, 6)), diff))
        out = self.run_driver(["prox " + " ".join(map(str, [*c[:6], *[d & 0xFFFF for d in c[6]]])) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, ref_prox(*c), c[:6])
        self.assertEqual(out[0], [0, 5, 0x0F, 0, 0, 0])
        self.assertEqual(out[1][:4], [0x81, 20, 0x0F, 0])
        self.assertEqual(out[2], [0x81, 20, 0x0F, 1, 40, 0x0B])
        self.assertEqual(out[8][:4], [0x80, 0, 0x0F, 1])

    def check_edges(self, cases):
        out = self.run_driver(["edge " + " ".join(str(v) for v in (*c[0], c[1], *c[2:])) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, [ref_edge(c[0], *c[2:])], c)
        return [got[0] for got in out]

    def test_edge_vendor_offsets(self):
        v = VENDOR_EDGE_OFFSETS
        cases = [(v, 0, 0, 100, 50, 5, 0), (v, 0, 0, 100, 50, 5, 7), (v, 0, 1, 100, 50, 0, 3),
                 (v, 0, 1, 100, 50, 12, 3), (v, 0, 0, 100, -50, 0, 0), (v, 0, 0, 100, 0, 0, 7),
                 (v, 0, 1, 100, 0, 0, 0), (v, 0, 1, 100, 0, 12, 7), (v, 0, 0, 100, 100, 0, 0),
                 (v, 0, 0, 100, 1000, 0, 7), (v, 0, 1, 100, -1000, 12, 0), (v, 0, 0, 0, 50, 0, 0),
                 (v, 0, 0, 0, 50, 0, 7), (v, 0, 1, 0, 50, 12, 0), (v, 0, 0, -100, 50, 0, 0),
                 (v, 0, 0, -100, 50, 0, 7), (v, 0, 0, 100, -32768, 0, 0), (v, 0, 0, 1, 32767, 0, 7)]
        out = self.check_edges(cases)
        self.assertEqual(out[:4], [64 + 10, 256 - 64 - 10, 64 + 10, 256 - 64 - 10])
        self.assertEqual(out[4], 64 + 10)
        self.assertEqual(out[5:8], [246, 10, 246])
        self.assertEqual(out[8:11], [127 + 10, 256 - 127 - 10, 256 - 127 - 10])
        self.assertEqual(out[11:14], [10, 246, 246])
        self.assertEqual(out[14:16], [0, 256])
        self.assertEqual(out[16:], [127 + 10, 256 - 127 - 10])

    def test_edge_mirror_follows_axis(self):
        v = (0, 0, 0, 0)
        cases = [(v, 0, axis, 80, 20, row, col) for axis in (0, 1) for row in (0, 1, 6, 12) for col in (0, 1, 3, 7)]
        out = self.check_edges(cases)
        for c, got in zip(cases, out):
            far = c[5] if c[2] else c[6]
            self.assertEqual(got, 256 - 32 if far else 32, c)

    def test_edge_offsets_signed_and_clamped(self):
        cases = []
        for offset in (0, 1, 0x7F, 0x80, 0x81, 0xF6, 0xFF):
            for axis in (0, 1):
                for far in (0, 1):
                    offsets = [0x55, 0x66, 0x77, 0x88]
                    offsets[2 * axis + far] = offset
                    row, col = (12 * far, 4) if axis else (4, 7 * far)
                    for inner in (0, 40, 400):
                        cases.append((tuple(offsets), 0xAA, axis, 100, inner, row, col))
        out = self.check_edges(cases)
        self.assertEqual(min(out), 0)
        self.assertEqual(max(out), 256)

    def test_edge_ignores_r0(self):
        v = VENDOR_EDGE_OFFSETS
        out = self.check_edges([(v, r0, 0, 90, 30, 3, 7) for r0 in (0, 10, 0xF6, 0xFF)])
        self.assertEqual(len(set(out)), 1)
        self.assertEqual(out[0], 256 - (30 * 128 // 90) - 10)

    def test_edge_axis_of_length_one(self):
        offsets = (3, 0xF0, 5, 0xE0)
        cases = [(offsets, 0xF0, 0, 100, 50, 4, 0), (offsets, 0xE0, 1, 100, 50, 0, 4)]
        self.assertEqual(self.check_edges(cases), [64 + 3, 64 + 5])

    def test_edge_inner_minimum(self):
        v = VENDOR_EDGE_OFFSETS
        cases = [(v, 0, 0, 32767, -32768, 0, 0), (v, 0, 1, 250, -32768, 12, 0), (v, 0, 0, -32768, -32768, 0, 0),
                 (v, 0, 0, -32768, -32768, 0, 7), (v, 0, 0, -1, -32768, 0, 0)]
        self.assertEqual(self.check_edges(cases), [127 + 10, 256 - 127 - 10, 0, 256, 0])

    def test_edge_random(self):
        rng = random.Random(11)
        cases = []
        for _ in range(3000):
            axis = rng.randrange(2)
            far = rng.randrange(2)
            row, col = rng.randrange(13), rng.randrange(8)
            if axis:
                row = 12 * far
            else:
                col = 7 * far
            peak = rng.choice((0, rng.randrange(1, 600), s16(rng.getrandbits(16))))
            inner = rng.choice((0, rng.randrange(-600, 600), s16(rng.getrandbits(16))))
            offsets = tuple(rng.choice((10, 0xF6, rng.getrandbits(8))) for _ in range(4))
            cases.append((offsets, rng.getrandbits(8), axis, peak, inner, row, col))
        self.check_edges(cases)

    def track_run(self, states, function, args=None, reference=None):
        args = args or [(0, 0)] * len(states)
        out = self.run_driver([st.line(function, *a) for st, a in zip(states, args)])
        results = []
        for st, (a, b), got in zip(states, args, out):
            expected_state = st.copy()
            ret = 0
            if function == 0:
                ref_tracker(expected_state)
            elif function == 1:
                ret = ref_rule(expected_state, a, b)
            elif function == 2:
                ref_post(expected_state)
            else:
                ref_gesture_post(expected_state)
            self.assertEqual(got, expected_state.result(ret), (function, a, b, st.v, st.script))
            results.append(st.load(got))
            results[-1].ret = got[0]
            results[-1].calls = [tuple(got[11 + SLOTS * SLOT_BYTES + SCRATCH + 5 * k:
                                           16 + SLOTS * SLOT_BYTES + SCRATCH + 5 * k]) for k in range(got[10 + SLOTS * SLOT_BYTES + SCRATCH])]
        return results

    def rule(self, st, s, j):
        return self.track_run([st], 1, [(s, j)])[0].ret

    def test_trk_rule_branches(self):
        base = lambda **kw: Track(no_cand=kw.pop("no_cand", 0)).cand(0, 300, 300).slot(0, **{
            "id": 0, "x": 300, "y": 300, "at_down": 1, "hold": 4, "age": 5, "vx": 100, "vy": 0, **kw})
        self.assertEqual(self.rule(base(), 0xFF, 0), 0)
        self.assertEqual(self.rule(base(x=151), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, at_down=0), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, hold=3), 0, 0), 0)
        self.assertEqual(self.rule(base(x=150, hold=4), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, vx=40, age=10), 0, 0), 0)
        self.assertEqual(self.rule(base(x=150, vx=40, age=9), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, vx=40, age=21), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, vx=41, age=10), 0, 0), 1)
        self.assertEqual(self.rule(base(x=150, vx=-32768, vy=-32767, age=10), 0, 0), 0)
        self.assertEqual(self.rule(base(x=0, no_cand=20), 0, 0), 0)
        self.assertEqual(self.rule(base(x=0, no_cand=21), 0, 0), 1)
        self.assertEqual(self.rule(base(x=1, no_cand=20), 0, 0), 1)
        self.assertEqual(self.rule(base(x=-300, no_cand=21), 0, 0), 0)
        self.assertEqual(self.rule(base(x=-299, no_cand=21), 0, 0), 1)
        self.assertEqual(self.rule(base(x=-899, at_down=0), 0, 0), 1)
        self.assertEqual(self.rule(base(x=-900, at_down=0), 0, 0), 0)
        self.assertEqual(self.rule(base(x=300, y=-900, at_down=2), 0, 0), 0)

    def test_trk_rule_random(self):
        rng = random.Random(21)
        states, args = [], []
        for _ in range(3000):
            st = random_track(rng)
            st.cfg[0x1C] = rng.choice((150, 0, 1, 255))
            st.cfg[0x2D] = rng.choice((5, 0, 1, 255))
            st.cfg[0x8D] = rng.choice((20, 0, 255))
            st.cfg[0x1B] = rng.choice((40, 0, 1, 39, 41, 255))
            states.append(st)
            args.append((rng.choice((0, 1, 5, 0xFF)), rng.randrange(6)))
        self.track_run(states, 1, args)

    def lift(self, slots, frames):
        out = []
        st = Track(touch_count=1).slot(0, id=0, flags=3, age=5, hold=0x85, x=200, y=200, col=3, row=6)
        for k in range(slots):
            st.slot(k, id=k, flags=3, age=5, hold=0x85, x=200 + 50 * k, y=200, col=3, row=6)
        st.v["touch_count"] = slots
        st.script.update(dx=20, dy=0)
        for _ in range(frames):
            st = self.track_run([st], 0)[0]
            out.append((st.v["touch_count"], [(st.b(k, 2), st.b(k, 1), st.b(k, 7), st.w(k, 0x0E)) for k in range(slots)],
                        st.calls))
        return out

    def test_trk_post_single_lift(self):
        frames = self.lift(1, 6)
        self.assertEqual([f[0] for f in frames], [1, 0, 0, 1, 1, 0])
        self.assertEqual(frames[0][1], [(1, 3, 4, 200)])
        self.assertEqual(frames[1][1], [(0, 3, 3, 200)])
        self.assertEqual(frames[2][1], [(0, 3, 2, 200)])
        self.assertEqual(frames[3][1], [(1, 3, 1, 220)])
        self.assertEqual(frames[3][2], [(4, 0, 9, 0, 0)])
        self.assertEqual(frames[4][1], [(1, 0, 0, 220)])
        self.assertEqual(frames[5][1], [(0, 0, 0, 220)])

    def test_trk_post_two_touches_keep_reporting(self):
        frames = self.lift(2, 6)
        self.assertEqual([f[0] for f in frames], [2, 2, 2, 2, 2, 0])
        self.assertEqual([f[1][0][2] for f in frames], [4, 3, 2, 1, 0, 0])
        self.assertEqual([f[1][0][1] for f in frames], [3, 3, 3, 3, 0, 0])
        self.assertEqual([len(f[2]) for f in frames], [0, 0, 0, 2, 0, 0])

    def test_trk_post_dead_band(self):
        states = []
        for band in (64, 0, 63, 65, 255):
            for dx, dy in ((15, 0), (16, 0), (17, 0), (8, 7), (8, 8), (-16, 0), (0, -15), (-10, -6), (0, 0)):
                st = Track(touch_count=1).slot(0, id=0, flags=3, age=5, hold=2, x=200, y=200)
                st.cfg[0xAE] = band
                st.script.update(dx=dx, dy=dy)
                states.append((band, dx, dy, st))
        out = self.track_run([s for *_, s in states], 2)
        for (band, dx, dy, _), got in zip(states, out):
            kept = (band >> 2) > abs(dx) + abs(dy)
            self.assertEqual((got.w(0, 0x0E), got.w(0, 0x10)), (200, 200) if kept else (200 + dx, 200 + dy),
                             (band, dx, dy))
        high = Track(touch_count=1).slot(0, id=0, flags=3, age=5, hold=2, x=200, y=200)
        high.cfg[0xAE], high.cfg[0xAF] = 0, 1
        high.script.update(dx=63, dy=0)
        self.assertEqual(self.track_run([high], 2)[0].w(0, 0x0E), 200)

    def test_trk_post_young_and_free(self):
        states = []
        for young in (0, 1, 2):
            for age in (0, 1, 2, 3, 0x81, 0x82):
                for hold in (0x85, 4, 2):
                    st = Track(touch_count=1, young_limit=young).slot(0, id=0, flags=3, age=age, hold=hold)
                    st.slot(1, id=0x0F, flags=3, age=9, hold=4, state=0x20)
                    states.append(st)
        out = self.track_run(states, 2)
        for st, got in zip(states, out):
            self.assertEqual(got.b(1, 7), 4)
            self.assertEqual(got.b(1, 2), 0)
        st = Track(touch_count=1, young_limit=1).slot(0, id=0, flags=3, age=1, hold=4)
        self.assertEqual(self.track_run([st], 2)[0].b(0, 7), 0)

    def test_trk_post_clamp_and_slot_counts(self):
        states = []
        for slots in (0, 1, 2, 5, 6):
            st = Track(touch_count=0)
            st.cfg[0x0B] = slots
            for k in range(6):
                st.slot(k, id=k, flags=3, age=4, hold=0x85, x=(-5, 600, 480, 0, 481, 240)[k],
                        y=(700, -1, 0, 480, 32767, -32768)[k])
            states.append(st)
        out = self.track_run(states, 2)
        for slots, got in zip((0, 1, 2, 5, 6), out):
            self.assertEqual(got.v["touch_count"], slots)
            for k in range(6):
                self.assertEqual(got.b(k, 2), 1 if k < slots else 0)
                self.assertEqual(got.b(k, 7), 4 if k < slots else 0x85)
        self.assertEqual([(out[4].w(k, 0x0E), out[4].w(k, 0x10)) for k in range(6)],
                         [(0, 480), (480, 0), (480, 0), (0, 480), (480, 480), (240, 0)])

    def test_trk_post_marker_order(self):
        st = Track(touch_count=1)
        st.slot(0, id=0, flags=3, age=5, hold=4).slot(1, id=1, flags=3, age=5, hold=0x85)
        got = self.track_run([st], 2)[0]
        self.assertEqual((got.v["touch_count"], got.b(0, 2), got.b(1, 2)), (2, 1, 1))
        st = Track(touch_count=1).slot(0, id=0, flags=3, age=5, hold=4)
        got = self.track_run([st], 2)[0]
        self.assertEqual((got.v["touch_count"], got.b(0, 2)), (0, 0))

    def test_trk_post_random(self):
        rng = random.Random(22)
        self.track_run([random_track(rng) for _ in range(2000)], 2)

    def test_tracker_paths(self):
        states = []
        for mode in (0, 5, 1, 2):
            for count in range(7):
                for cost in (0, 1, 2, 6, 0x100, 0x101):
                    st = Track(mode=mode, cand_count=count, no_cand=7)
                    st.slot(0, id=0, flags=3, age=5, hold=4, x=100, y=100).slot(3, id=3, hold=0, flags=3)
                    for j in range(count):
                        st.cand(j, 100 + 200 * j, 100)
                    st.scratch = bytearray(range(SCRATCH))
                    st.script.update(cost=cost, live=2, s2c=[0, 3, 0xFF, 0xFF, 0xFF, 0xFF],
                                     c2s=[1, 0xFF, 0, 0xFF, 0xFF, 0xFF])
                    states.append((mode, count, cost, st))
        out = self.track_run([s for *_, s in states], 0)
        for (mode, count, cost, st), got in zip(states, out):
            if mode == 5:
                self.assertEqual(got.calls, [])
                self.assertEqual(got.slots, st.slots)
                self.assertEqual(got.scratch, st.scratch)
                self.assertEqual(got.v, st.v)
                continue
            self.assertEqual(got.b(3, 0), 0x0F)
            self.assertEqual(got.v["no_cand"], 8 if count == 0 else 7)
            kinds = [c[0] for c in got.calls]
            if count == 0:
                self.assertEqual(kinds, [])
            elif cost & 0xFF == 0:
                self.assertEqual(kinds, [1] + [3] * count)
                self.assertEqual({c[1:3] for c in got.calls[1:]}, {(1, 0xFF)})
            elif cost & 0xFF == 1:
                self.assertEqual(kinds, [1, 3])
            else:
                self.assertEqual(kinds, [1, 2] + [3] * count)
                self.assertEqual(got.calls[1], (2, 12, 6, 2, count))

    def test_tracker_no_cand_frames(self):
        states = []
        for no_cand in (0, 998, 999, 1000, 1001, 0xFFFF):
            for count, slot in ((0, None), (0, dict(id=0, flags=3, age=5, hold=0x85)),
                                (0, dict(id=0, flags=3, age=5, hold=1)), (1, dict(id=0, flags=3, age=5, hold=1))):
                st = Track(cand_count=count, no_cand=no_cand, touch_count=2)
                if slot:
                    st.slot(0, **slot)
                states.append((no_cand, count, slot, st))
        out = self.track_run([s for *_, s in states], 0)
        for (no_cand, count, slot, st), got in zip(states, out):
            counted = no_cand + 1 if count == 0 and no_cand < 1000 else no_cand
            dying = slot is not None and slot["hold"] == 1
            self.assertEqual(got.v["no_cand"], 0 if dying else counted, (no_cand, count, slot))

    def test_tracker_slot_counts(self):
        states = []
        for slots in (0, 1, 6):
            st = Track(cand_count=0)
            st.cfg[0x0B] = slots
            for k in range(6):
                st.slot(k, id=k, hold=0)
            st.script.update(cost=0)
            states.append(st)
        out = self.track_run(states, 0)
        for slots, got in zip((0, 1, 6), out):
            self.assertEqual(list(got.scratch[:6]), [0xFF] * slots + [0] * (6 - slots))
            self.assertEqual([got.b(k, 0) for k in range(6)], [0x0F] * slots + list(range(slots, 6)))

    def test_tracker_random(self):
        rng = random.Random(23)
        self.track_run([random_track(rng) for _ in range(3000)], 0)

    def test_gesture_post(self):
        states = []
        for gesture_state in (0, 1, 0x80):
            for mask in (0x8000FFFF, 0, 1, 0x80000000):
                for code in (0, 0xFE, 0xFF, 1, 2, 16, 17, 31, 32, 33, 0x101):
                    st = Track(gesture_state=gesture_state, tick_period=9, quiet=50, period_hold=1)
                    st.cfg.update({0x1F8: mask & 0xFF, 0x1F9: mask >> 8 & 0xFF, 0x1FA: mask >> 16 & 0xFF,
                                   0x1FB: mask >> 24})
                    for k in range(6):
                        st.slot(k, id=k, hold=4, flags=3)
                    st.script.update(gesture=code)
                    states.append((gesture_state, mask, code, st))
        out = self.track_run([s for *_, s in states], 3)
        for (gesture_state, mask, code, st), got in zip(states, out):
            called = gesture_state != 0 and mask != 0
            self.assertEqual(got.calls, [(5, 0, 0, 0, 0)] if called else [])
            woke = called and code & 0xFF == 0xFF
            self.assertEqual((got.v["tick_period"], got.v["period_hold"], got.v["quiet"]),
                             (12, 2, 0) if woke else (9, 1, 50))
            self.assertEqual([got.b(k, 0) for k in range(6)], [0x0F] * 6 if woke else list(range(6)))
        rng = random.Random(24)
        self.track_run([random_track(rng) for _ in range(1000)], 3)

    def test_irq2_gpio(self):
        rng = random.Random(25)
        cases = [(0, 0, 0, 0), (1, 0xFF, 0, 0), (0x80, 0x80, 0x12, 1), (0xFF, 0xFF, 0xFF, 7)]
        cases += [tuple(rng.randrange(256) for _ in range(4)) for _ in range(200)]
        out = self.run_driver([f"irq2 {m} {a} {c} {t}" for m, a, c, t in cases])
        for case, row in zip(cases, out):
            finals, trace = split_trace(row, 3)
            self.assertEqual((finals, trace), ref_irq2(*case[:3], case[3]), case)

    def sleep_run(self, loops):
        out = self.run_driver([lp.sleep_line() for lp in loops])
        results = []
        for lp, row in zip(loops, out):
            finals, trace = split_trace(row, 11)
            want = lp.run_sleep()
            self.assertEqual(trace, lp.trace, lp.sleep_line())
            self.assertEqual(finals, want, lp.sleep_line())
            results.append(trace)
        return results

    def test_frame_wait_awake(self):
        trace, = self.sleep_run([Loop(tick_waits=3, flags=0x41, counter2=0x01FFFFFF)])
        self.assertEqual([e[0] for e in trace].count(WFI), 3)
        self.assertNotIn(DEEP_SLEEP, [e[0] for e in trace])
        self.assertEqual(trace[-3:], [(ACCESS, COUNTER2_RAM, 0x01FFFFFF), (ACCESS, COUNTER2_RAM, 0x02000000),
                                      (ACCESS, HALT_RAM, 0)])

    def test_frame_wait_deep_sleep(self):
        lp = Loop(tick_waits=1, flags=0x18, wake_waits=3, pin=5, port=0x01, sysctl=0x10000001, counter2=7)
        trace, = self.sleep_run([lp])
        sleep = trace.index((DEEP_SLEEP, 0, 0x09011801))
        self.assertEqual(trace[sleep - 2:sleep], [(ACCESS, ANALOG_POWER_DOWN, 1), (ACCESS, SYSTEM_CONTROL, 0x10000009)])
        self.assertEqual(trace[sleep + 1:sleep + 3], [(ACCESS, INT_PORT, 0x21), (ACCESS, FLAGS_RAM, 0x08)])
        waits = [e for e in trace[sleep:] if e[0] == WFI]
        self.assertEqual(len(waits), 3)
        self.assertTrue(all(e[1] == 1 and e[2] >> 16 & 0xFF == 1 for e in waits))
        self.assertEqual((lp.apd, lp.flags, lp.counter2), (0, 0x19, 8))

    def test_frame_wait_halt_and_escape(self):
        self.sleep_run([Loop(tick_waits=0, halt=1, wfi_limit=3), Loop(tick_waits=5, wfi_limit=2),
                        Loop(tick_waits=0, flags=8, wake_waits=9, wfi_limit=4),
                        Loop(tick_waits=2, flags=0x08, wake_waits=1, halt=0x80, wfi_limit=6)])

    def test_frame_wait_random(self):
        rng = random.Random(26)
        self.sleep_run([random_loop(rng) for _ in range(400)])

    def test_mode_loop_dispatch(self):
        cases = [(0, 0, 3), (0, 1, 4), (0, 2, 4), (0, 3, 9), (6, 0, 3), (6, 2, 7), (0, 1, 0)]
        out = self.run_driver([f"modes {m} {at} {limit}" for m, at, limit in cases])
        for (mode, at, limit), row in zip(cases, out):
            lp = Loop(mode=mode, mode6_at=at, wfi_limit=limit)
            finals, trace = split_trace(row, 3)
            want = lp.run_modes()
            self.assertEqual(finals, want, (mode, at, limit))
            self.assertEqual([e if e[0] != WFI else e[:2] for e in trace],
                             [e if e[0] != WFI else e[:2] for e in lp.trace], (mode, at, limit))


if __name__ == "__main__":
    unittest.main()

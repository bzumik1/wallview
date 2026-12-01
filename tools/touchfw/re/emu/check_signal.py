import argparse
import random
import struct
import sys

from unicorn import UC_HOOK_MEM_WRITE

import signal_models as sm
from check_assign import trk_assign
from check_cost import model_cost
from emucommon import CB_DIV, CB_MOD, DEFAULT_FLASH, DEFAULT_ROM, CFG_BASE, call, load_images, new_cpu

STACK = 0x20000F00


class Field:
    def __init__(self, name, addr, fmt):
        self.name, self.addr, self.fmt = name, addr, "<" + fmt
        self.size = struct.calcsize(self.fmt)
        self.count = len(struct.unpack(self.fmt, bytes(self.size)))

    def write(self, mu, value):
        values = value if self.count > 1 else [value]
        mu.mem_write(self.addr, struct.pack(self.fmt, *values))

    def read(self, mu):
        values = list(struct.unpack(self.fmt, bytes(mu.mem_read(self.addr, self.size))))
        return values if self.count > 1 else values[0]


def fields(*specs):
    return [Field(*s) for s in specs]


class Check:
    entry = None
    args = ()
    default_cases = 2000
    sequence = 1
    peripherals = False

    def __init__(self, flash, rom, rng, fault):
        self.base, self.rom, self.rng, self.fault = flash, rom, rng, fault

    def image(self):
        return self.base

    def run(self, cases):
        bad = 0
        total = 0
        for case in range(cases):
            flash = self.image()
            cfg = sm.Cfg(flash)
            mu = new_cpu(flash, self.rom, peripherals=self.peripherals)
            mu.mem_write(CB_DIV, struct.pack("<I", 0x045D))
            mu.mem_write(CB_MOD, struct.pack("<I", 0x0465))
            self.prepare(mu, cfg)
            st = self.state(cfg)
            for _ in range(self.sequence):
                self.step_input(st, cfg)
                for f in self.fields:
                    f.write(mu, st[f.name])
                self.before_call(mu, st, cfg)
                call(mu, self.entry, self.call_args(st), STACK, 5_000_000)
                self.model(st, cfg, self.fault)
                got = {f.name: f.read(mu) for f in self.fields}
                got = self.extra_read(mu, got, st, cfg)
                total += 1
                diff = {k: (got[k], st[k]) for k in got if not self.same(k, got[k], st[k], st)}
                if diff:
                    bad += 1
                    if bad <= 3:
                        print("MISMATCH case", case, {k: show(v) for k, v in diff.items()})
                    st.update(got)
        return total, bad

    def prepare(self, mu, cfg):
        pass

    def step_input(self, st, cfg):
        pass

    def before_call(self, mu, st, cfg):
        pass

    def call_args(self, st):
        return self.args

    def extra_read(self, mu, got, st, cfg):
        return got

    def same(self, name, a, b, st):
        return a == b


def show(pair):
    a, b = pair
    if isinstance(a, list):
        return [(i, x, y) for i, (x, y) in enumerate(zip(a, b)) if x != y][:6]
    return {"emulated": a, "model": b}


def patched(flash, rng, choices):
    image = bytearray(flash)
    for off, fmt, values in choices:
        if rng.random() < 0.5:
            struct.pack_into("<" + fmt, image, CFG_BASE + off, rng.choice(values))
    return image


class FramePeriod(Check):
    entry = 0xD49E
    default_cases = 20000
    fields = fields(("flags", 0x20000AB0, "B"), ("key_state", 0x20000A60, "B"), ("quiet_frames", 0x20000A1D, "B"),
                    ("period_hold", 0x20000A31, "B"), ("period", 0x20000A1E, "B"), ("tick", 0x20000AA0, "B"))

    def state(self, cfg):
        r = self.rng
        return dict(flags=r.choice([0, 4, 2, 6]), key_state=r.choice([0, 0, 0, 0x80, 1]),
                    quiet_frames=r.choice([0, 1, 5, 198, 199, 200, 201, 255, r.randint(0, 255)]),
                    period_hold=r.choice([0, 0, 1, 0x81, 2, 0x80]), period=r.choice([9, 12, 12, 9, 60]), tick=0)

    model = staticmethod(sm.frame_period)


class DropWeak(Check):
    entry = 0xA14C
    default_cases = 5000
    fields = fields(("map", 0x20000668, "104h"), ("cand_count", 0x20000A1F, "B"), ("detect_thr", 0x20000A1A, "B"),
                    ("cands", 0x2000091A, "18H"), ("peaks", 0x2000090E, "12B"))

    def state(self, cfg):
        r = self.rng
        n = r.randint(0, 6)
        m = [r.randint(-20, 30) for _ in range(104)]
        peaks = []
        for _ in range(n):
            c, row = r.randint(0, 7), r.randint(0, 12)
            m[row * 8 + c] = r.randint(30, 400) if r.random() < 0.85 else r.randint(-50, 60)
            peaks += [c, row]
        peaks += [r.randint(0, 255) for _ in range(12 - len(peaks))]
        return dict(map=m, cand_count=n, detect_thr=r.choice([20, 37, 46, 60, 80]),
                    cands=[r.randint(0, 2000) for _ in range(18)], peaks=peaks)

    model = staticmethod(sm.drop_weak_cands)

    def same(self, name, a, b, st):
        n = st["cand_count"]
        if name == "cands":
            return a[:3 * n] == b[:3 * n]
        if name == "peaks":
            return a[:2 * n] == b[:2 * n]
        return a == b


class Drift(Check):
    entry = 0xCEE8
    default_cases = 4000
    fields = fields(("map", 0x20000668, "104h"), ("ref", 0x20000398, "104B"), ("quiet_frames", 0x20000A1D, "B"),
                    ("drift_block", 0x20000A5C, "B"), ("cm_pos", 0x20000A16, "h"), ("cm_neg", 0x20000A18, "h"),
                    ("frames_since_reset", 0x20000A1B, "B"))

    def image(self):
        return patched(self.base, self.rng, [(0x01, "B", [12, 16, 32, 48, 127, 0x8C])])

    def state(self, cfg):
        r = self.rng
        lim = 2 * (cfg[0x01] & 0x7F)
        m = [r.choice([0, 0, r.randint(-30, 30), r.randint(lim - 3, lim + 40), r.randint(-300, 300)]) for _ in range(104)]
        return dict(map=m, ref=[r.randint(0, 255) for _ in range(104)],
                    quiet_frames=r.choice([0, 3, 4, 5, 6, 99, 199, 98, 100, 255, r.randint(0, 255)]),
                    drift_block=r.choice([0, 0, 0, 0, 3]), cm_pos=r.choice([r.randint(-2100, 300), 119, 120, 32767]),
                    cm_neg=r.choice([r.randint(-300, 2100), -139, -140, -32768]),
                    frames_since_reset=r.choice([1, 4, 5, 6, 200]))

    model = staticmethod(sm.baseline_drift)


class RefMinusRaw(Check):
    entry = 0xD0BA
    default_cases = 4000
    fields = fields(("map", 0x20000668, "104h"), ("ref", 0x20000398, "104B"), ("ref2", 0x20000500, "104B"),
                    ("scan_mask", 0x20000A38, "Q"), ("forced_mask", 0x20000A40, "Q"), ("flags2", 0x20000AB1, "B"),
                    ("period_hold", 0x20000A31, "B"), ("detect_thr", 0x20000A1A, "B"),
                    ("frames_since_reset", 0x20000A1B, "B"), ("cm_pos", 0x20000A16, "h"), ("cm_neg", 0x20000A18, "h"),
                    ("pos_cols", 0x20000A58, "I"), ("neg_cols", 0x20000A54, "I"))

    def image(self):
        return patched(self.base, self.rng, [(0x01, "B", [12, 16, 32, 48, 80, 127]),
                                             (0xB2, "h", [-12, -40, -128, -13, -7]), (0x9A, "B", [0, 1, 1])])

    def state(self, cfg):
        r = self.rng
        ref = [r.randint(150, 220) if r.random() < 0.98 else r.randint(0, 255) for _ in range(104)]
        mode = r.random()
        raw = []
        for n in range(104):
            v = ref[n] + r.randint(-3, 3) + (r.randint(-60, 60) if mode < 0.3 else 0)
            raw.append(max(0, min(255, v)))
        for _ in range(r.randint(0, 3)):
            row, col, amp = r.randint(0, 12), r.randint(0, 7), r.randint(20, 150)
            for dr in (-1, 0, 1):
                for dc in (-1, 0, 1):
                    if 0 <= row + dr < 13 and 0 <= col + dc < 8:
                        i = (row + dr) * 8 + col + dc
                        raw[i] = max(0, raw[i] - (amp if dr == dc == 0 else amp // 3))
        if r.random() < 0.2:
            row, off = r.randint(0, 12), r.randint(-40, 40)
            for c in range(8):
                raw[row * 8 + c] = max(0, min(255, raw[row * 8 + c] + off))
        return dict(map=raw, ref=ref, ref2=[r.randint(0, 255) for _ in range(104)],
                    scan_mask=r.getrandbits(13) if r.random() < 0.7 else 0,
                    forced_mask=r.getrandbits(13) if r.random() < 0.5 else 0, flags2=r.choice([0, 4, 1, 5]),
                    period_hold=r.choice([0, 0, 1, 0x81, 2]), detect_thr=r.choice([37, 49, 61, 46, 80, 20]),
                    frames_since_reset=r.choice([2, 3, 5, 6, 7, 50, 200]), cm_pos=r.randint(-2100, 300),
                    cm_neg=r.randint(-300, 2100), pos_cols=r.getrandbits(8), neg_cols=r.getrandbits(8))

    model = staticmethod(sm.ref_minus_raw)


class NoiseClassify(Check):
    entry = 0xB9D0
    default_cases = 300
    sequence = 40
    fields = fields(("lmin", 0x20000688, "8h"), ("lmax", 0x20000698, "8h"), ("frames_since_reset", 0x20000A1B, "B"),
                    ("lmean", 0x20000370, "8B"), ("lnoise", 0x2000037A, "8B"), ("lacc", 0x20000384, "8h"),
                    ("prev_level", 0x20000AC8, "B"), ("noise_hold", 0x20000A4A, "B"), ("detect_thr", 0x20000A1A, "B"),
                    ("young_limit", 0x20000A49, "B"), ("level_class", 0x20000A48, "B"),
                    ("noise_mask", 0x20000ADC, "I"), ("mask12", 0x20000AD0, "I"), ("mask16", 0x20000AD4, "I"),
                    ("mask32", 0x20000AD8, "I"), ("quiet_mask", 0x20000ACC, "I"), ("quiet_count", 0x20000AE4, "B"),
                    ("noisy_count", 0x20000AE5, "B"), ("neg_count", 0x20000A30, "B"), ("diag_c", 0x20000A5D, "B"))

    def state(self, cfg):
        r = self.rng
        self.base_level = [r.randint(0, 40) for _ in range(8)]
        self.amp = r.choice([0, 3, 8, 12, 20, 40, 80, 300])
        self.frame = 0
        return dict(lmin=[0] * 8, lmax=[0] * 8, frames_since_reset=1, lmean=[r.randint(0, 255) for _ in range(8)],
                    lnoise=[r.randint(0, 255) for _ in range(8)], lacc=[r.randint(-100, 1000) for _ in range(8)],
                    prev_level=r.choice([1, 2, 5]), noise_hold=r.choice([0, 3, 0xF0]),
                    detect_thr=cfg[0x00], young_limit=1, level_class=1, noise_mask=0, mask12=0, mask16=0, mask32=0,
                    quiet_mask=0, quiet_count=0, noisy_count=0, neg_count=r.choice([0, 0, 0, 3]),
                    diag_c=r.choice([0, 0, 0, 5, cfg[0x2C], 255]))

    def step_input(self, st, cfg):
        r = self.rng
        self.frame += 1
        st["frames_since_reset"] = min(self.frame, 200)
        lo, hi = [], []
        for c in range(8):
            a = self.base_level[c] + r.randint(0, 4)
            n = r.randint(0, self.amp) if r.random() < 0.7 else r.randint(0, 6)
            if r.random() < 0.02:
                a, n = 0x7FFF, -0x7FFF
            lo.append(a)
            hi.append(a + n)
        st["lmin"], st["lmax"] = lo, hi

    model = staticmethod(sm.noise_classify)


class PinModes(Check):
    default_cases = 3000
    peripherals = True
    fields = fields(("page", 0x40001000, "256B"), ("key_select", 0x20000A21, "B"))

    def state(self, cfg):
        r = self.rng
        kind = r.choice(["pin_mode", "rx_pins_mode", "rx_comp_load"])
        self.entry = {"pin_mode": 0xB75A, "rx_pins_mode": 0xB524, "rx_comp_load": 0xB660}[kind]
        key_select = r.choice([0, 0, 0, 1])
        if kind == "pin_mode":
            sel = r.choice([0, 1, 1, 2])
            pins = cfg[0x03] if sel == 1 else (4 if key_select == 1 else cfg[0x04])
            args = (sel, r.randint(0, 4), r.randrange(pins))
        elif kind == "rx_pins_mode":
            args = (r.randint(0, 4),)
        else:
            args = (r.randint(0, 4), r.randint(0, 12))
        comp = [r.randint(0, 255) for _ in range(104)]
        return dict(kind=kind, args=args, comp=comp, page=[r.randint(0, 255) for _ in range(256)],
                    key_select=key_select)

    def before_call(self, mu, st, cfg):
        mu.mem_write(0x200007D0, bytes(st["comp"]))

    def call_args(self, st):
        return st["args"]

    model = staticmethod(sm.pin_modes)


class Tracker(Check):
    entry = 0x12E0
    default_cases = 400
    sequence = 40
    peripherals = True
    fields = fields(("slots", 0x2000093E, "216B"), ("cand_count", 0x20000A1F, "B"), ("cands", 0x2000091A, "18H"),
                    ("peaks", 0x2000090E, "12B"), ("young_limit", 0x20000A49, "B"), ("level_class", 0x20000A48, "B"),
                    ("touch_count", 0x20000A23, "B"), ("no_cand_frames", 0x20000006, "H"), ("mode", 0x20000AB2, "B"))

    def image(self):
        return patched(self.base, self.rng, [(0xAE, "H", [64, 0, 16, 200]), (0x2D, "B", [5, 3, 7]),
                                             (0x97, "B", [0, 1]), (0x1C, "B", [150, 40])])

    def state(self, cfg):
        r = self.rng
        slots = [r.randint(0, 255) for _ in range(216)]
        for i in range(6):
            slots[36 * i] = 0x0F
            slots[36 * i + 1] = slots[36 * i + 2] = slots[36 * i + 7] = 0
        self.fingers = []
        return dict(slots=slots, cand_count=0, cands=[0] * 18, peaks=[0xFF] * 12, young_limit=1, level_class=1,
                    touch_count=0, no_cand_frames=r.choice([0, 1000, 5]), mode=0)

    def step_input(self, st, cfg):
        r = self.rng
        if r.random() < 0.15 and len(self.fingers) < 4:
            self.fingers.append([r.randint(0, 480), r.randint(0, 480), r.randint(-25, 25), r.randint(-25, 25)])
        if self.fingers and r.random() < 0.08:
            self.fingers.pop(r.randrange(len(self.fingers)))
        cands = []
        for f in self.fingers:
            f[0] = max(0, min(480, f[0] + f[2] + r.randint(-3, 3)))
            f[1] = max(0, min(480, f[1] + f[3] + r.randint(-3, 3)))
            if r.random() < 0.15:
                continue
            x, y = f[0], f[1]
            if r.random() < 0.05:
                x, y = r.randint(0, 40), r.randint(0, 40)
            col, row = min(7, x // 60), min(12, y * 13 // 481)
            if r.random() < 0.05:
                col, row = r.randint(0, 7), r.randint(0, 12)
            cands.append((x, y, r.randint(0, 3000), col, row))
        r.shuffle(cands)
        cands = cands[:cfg[0x0B]]
        st["cand_count"] = len(cands)
        for j, (x, y, amp, col, row) in enumerate(cands):
            st["cands"][3 * j:3 * j + 3] = [x, y, amp]
            st["peaks"][2 * j:2 * j + 2] = [col, row]
        st["young_limit"] = r.choice([1, 1, 1, 1, 2, 3])
        st["level_class"] = r.choice([1, 1, 2, 3])
        st["mode"] = r.choice([0] * 30 + [5])

    def model(self, st, cfg, fault):
        sm.tracker(st, cfg, fault, model_cost, trk_assign)


class CbRow(Check):
    entry = 0x0E94
    default_cases = 5000
    MARKS = 0x20000F80
    fields = fields(("map", 0x20000668, "104h"), ("hist1", 0x2000044C, "104B"), ("hist2", 0x200005B4, "104B"),
                    ("ref", 0x20000398, "104B"), ("pass_marker", 0x20000000, "B"),
                    ("frames_since_reset", 0x20000A1B, "B"), ("marks", 0x20000F80, "Q"))

    def image(self):
        image = patched(self.base, self.rng, [(0x98, "B", [0, 1, 2]), (0x01, "B", [12, 48, 127]),
                                              (0xB2, "h", [-12, -40, -7])])
        if self.rng.random() < 0.3:
            image[0x0F71] = image[0x0F8B] = 0xE0
        return image

    def state(self, cfg):
        r = self.rng
        ref = [r.randint(150, 220) for _ in range(104)]
        m = [max(0, min(255, ref[n] + r.choice([0, r.randint(-30, 30), r.randint(-150, 40)]))) for n in range(104)]
        self.row = r.randint(0, 12)
        return dict(map=m, hist1=[r.randint(0, 255) for _ in range(104)], hist2=[r.randint(0, 255) for _ in range(104)],
                    ref=ref, pass_marker=r.choice([0, 3, 7, 12, 0xFF, r.randint(0, 12)]),
                    frames_since_reset=r.choice([1, 2, 6, 200]), marks=r.getrandbits(13) if r.random() < 0.5 else 0,
                    row=self.row)

    def call_args(self, st):
        return (0x20000668 + 2 * st["row"] * 8, st["row"], self.MARKS)

    model = staticmethod(sm.cb_row)


class RowSpread(Check):
    entry = 0x025C
    default_cases = 3000
    fields = fields(("line_cal", 0x20000884, "13B"), ("comp", 0x200007D0, "104B"), ("row_spread", 0x20000001, "B"))

    def state(self, cfg):
        r = self.rng
        base = r.randint(20, 30)
        return dict(line_cal=[r.choice([base, r.randint(0, 255)]) for _ in range(13)],
                    comp=[r.choice([r.randint(150, 250), r.randint(0, 255)]) for _ in range(104)], row_spread=0)

    model = staticmethod(sm.row_spread_stat)


class RaisedMap(Check):
    entry = 0x04F2
    default_cases = 3000
    fields = fields(("hist1", 0x2000044C, "104B"), ("frame_counter", 0x2000000C, "I"),
                    ("raised_frames", 0x20000005, "B"), ("palm", 0x20000002, "B"))

    def state(self, cfg):
        r = self.rng
        h = [r.randint(150, 220) for _ in range(104)]
        kind = r.random()
        if kind < 0.2:
            h[r.randrange(104)] = 255
        elif kind < 0.5:
            row = r.randrange(13)
            h[row * 8:row * 8 + 8] = [r.randint(0, r.choice([10, 11, 59, 60, 100])) for _ in range(8)]
        return dict(hist1=h, frame_counter=r.choice([5, 10, 11, 5000]), raised_frames=r.choice([0, 5, 99, 100, 200]),
                    palm=r.choice([0, 0, 3]))

    model = staticmethod(sm.raised_map_counter)


class NoiseStat(Check):
    entry = 0x068A
    default_cases = 4000
    peripherals = True
    fields = fields(("map", 0x20000668, "104h"), ("stats", 0x20000890, "12H"), ("row_spread", 0x20000001, "B"),
                    ("neg_peak", 0x20000008, "H"), ("flags", 0x20000AB0, "B"), ("raised_frames", 0x20000005, "B"),
                    ("flag3", 0x20000003, "B"), ("palm", 0x20000002, "B"), ("frame_counter", 0x2000000C, "I"),
                    ("quiet_frames", 0x20000A1D, "B"), ("detect_thr", 0x20000A1A, "B"))

    def state(self, cfg):
        r = self.rng
        m = [r.randint(-8, 8) for _ in range(104)]
        for _ in range(r.choice([0, 1, 2, 4])):
            row, col, amp = r.randrange(13), r.randrange(8), r.choice([40, 100, 300, -200])
            for dr in (-1, 0, 1):
                for dc in (-1, 0, 1):
                    if 0 <= row + dr < 13 and 0 <= col + dc < 8:
                        m[(row + dr) * 8 + col + dc] += amp if dr == dc == 0 else amp // 3
        if r.random() < 0.15:
            m = [v + r.randint(-80, 80) for v in m]
        if r.random() < 0.1:
            m = [v - r.randint(0, 60) for v in m]
        return dict(map=m, stats=[r.randint(0, 0xFFFF) for _ in range(12)], row_spread=r.choice([0, 10, 25, 26, 200]),
                    neg_peak=r.choice([1000, 6000, 150, 0]), flags=r.choice([0, 8, 2, 1]),
                    raised_frames=r.choice([0, 20, 21, 100]), flag3=r.choice([0, 0, 0, 1]),
                    palm=r.choice([0, 0, 1, 9, 10, 59, 60]), frame_counter=r.choice([50, 100, 101, 70000]),
                    quiet_frames=r.choice([0, 7, 200]), detect_thr=r.choice([37, 46, 80]))

    model = staticmethod(sm.noise_stat_cm)


class Proximity(Check):
    entry = 0x09FC
    default_cases = 200
    sequence = 30
    peripherals = True
    fields = fields(("map", 0x20000668, "104h"), ("enable", 0x2000005B, "B"), ("hold", 0x20000066, "B"),
                    ("cand_count", 0x20000A1F, "B"), ("gpio", 0x40001000, "B"))

    def state(self, cfg):
        r = self.rng
        self.level = r.choice([0, 6, 10, 14, 40])
        return dict(map=[0] * 104, enable=r.choice([0, 1, 0x80, 0x81, 0x7F]), hold=r.choice([0, 3, 20]),
                    cand_count=0, gpio=r.randint(0, 255))

    def step_input(self, st, cfg):
        r = self.rng
        n = max(0, min(40, self.level + r.randint(-6, 6)))
        st["map"] = [r.randint(10, 60) if i < n else r.randint(-20, 9) for i in range(104)]
        r.shuffle(st["map"])
        st["cand_count"] = r.choice([0, 0, 1, 2])
        st["gpio"] = r.randint(0, 255)

    model = staticmethod(sm.proximity)


class ReportBuild(Check):
    entry = 0x894C
    default_cases = 4000
    fields = fields(("report", 0x20000010, "81B"), ("slots", 0x2000093E, "216B"), ("touch_count", 0x20000A23, "B"),
                    ("key_state", 0x20000A60, "B"), ("key_aux", 0x20000A62, "B"), ("diag_b", 0x20000A2E, "H"),
                    ("diag_a", 0x20000A2C, "H"), ("diag_c", 0x20000A5D, "B"), ("detect_thr", 0x20000A1A, "B"),
                    ("i2c_base", 0x20000AEC, "I"))

    def image(self):
        return patched(self.base, self.rng, [(0x27, "B", [0, 1, 2])])

    def state(self, cfg):
        r = self.rng
        slots = [r.randint(0, 255) for _ in range(216)]
        for i in range(6):
            slots[36 * i] = r.choice([i, i, 0x0F])
            slots[36 * i + 1] = r.choice([3, 0, 3])
            slots[36 * i + 2] = r.choice([1, 1, 0, 0x20])
        return dict(report=[r.randint(0, 255) for _ in range(81)], slots=slots, touch_count=r.choice([0, 1, 3, 6]),
                    key_state=r.choice([0, 0, 0, 0x80, 0x83]), key_aux=r.randint(0, 255), diag_b=r.randint(0, 0xFFFF),
                    diag_a=r.randint(0, 0xFFFF), diag_c=r.randint(0, 255), detect_thr=r.randint(0, 255),
                    i2c_base=0x20000010)

    model = staticmethod(sm.report_build)


class Ref2Update(Check):
    entry = 0x9FB0
    default_cases = 3000
    fields = fields(("quiet_frames", 0x20000A1D, "B"), ("ref2", 0x20000500, "104B"), ("hist1", 0x2000044C, "104B"),
                    ("comp", 0x200007D0, "104B"), ("profile", 0x200008BE, "8H"), ("profile_copy", 0x200008E6, "8H"),
                    ("diag_c", 0x20000A5D, "B"), ("cand_count", 0x20000A1F, "B"))

    def state(self, cfg):
        r = self.rng
        return dict(quiet_frames=r.choice([29, 59, 28, 0, 255, r.randint(0, 255)]),
                    ref2=[r.randint(0, 255) for _ in range(104)], hist1=[r.randint(0, 255) for _ in range(104)],
                    comp=[r.randint(0, 255) for _ in range(104)], profile=[r.randint(0, 0xFFFF) for _ in range(8)],
                    profile_copy=[r.randint(0, 0xFFFF) for _ in range(8)],
                    diag_c=r.randrange(max(1, cfg[0x2C])), cand_count=r.randint(0, 6))

    model = staticmethod(sm.ref2_update)


class NoiseListen(Check):
    entry = 0xCB88
    default_cases = 2000
    peripherals = True
    fields = fields(("page", 0x40001000, "256B"), ("lmin", 0x20000688, "8h"), ("lmax", 0x20000698, "8h"),
                    ("lsamp", 0x200006A8, "8h"), ("listen_gain", 0x20000A24, "B"), ("line_cal", 0x20000884, "13B"),
                    ("comp", 0x200007D0, "8B"), ("frames_since_reset", 0x20000A1B, "B"), ("flags2", 0x20000AB1, "B"),
                    ("mode", 0x20000AB2, "B"))

    def image(self):
        return patched(self.base, self.rng, [(0x13, "B", [0x85, 0x05]), (0x8E, "B", [0, 1]), (0x10, "B", [8, 3, 1]),
                                             (0x0F, "B", [1, 0, 0x81, 2]), (0xA6, "H", [8, 20, 1])])

    def state(self, cfg):
        r = self.rng
        page = [r.randint(0, 255) for _ in range(256)]
        page[0x80] &= 0xF8
        page[0x81] &= 0xFE
        page[0x6E] = r.choice([cfg[0x67], r.randint(0, 255), 1, 0])
        level = r.choice([2, 8, 16, 40, 200])
        scale = 1 << (cfg[0x0F] & 0x7F)
        self.vectors = [[min(0x7FFF, max(0, (level + r.randint(-level // 2 - 1, level)) * scale)) for _ in range(8)]
                        for _ in range(300)]
        return dict(page=page, lmin=[r.randint(-100, 100) for _ in range(8)], lmax=[r.randint(-100, 100) for _ in range(8)],
                    lsamp=[r.randint(0, 255) for _ in range(8)], listen_gain=r.randint(1, 20),
                    line_cal=[r.randint(0, 255) for _ in range(13)], comp=[r.randint(0, 63) for _ in range(8)],
                    frames_since_reset=r.choice([1, 1, 2, 200]), flags2=r.randint(0, 255), mode=0,
                    vectors=self.vectors)

    def before_call(self, mu, st, cfg):
        feed = iter(self.vectors)
        ptrs = [cfg.u32(0x150 + 4 * c) for c in range(cfg[0x04])]

        def on_start(uc, access, address, size, value, data):
            vec = next(feed)
            for c, ptr in enumerate(ptrs):
                uc.mem_write(ptr + 2, struct.pack("<H", vec[c]))
            flags2 = uc.mem_read(0x20000AB1, 1)[0]
            uc.mem_write(0x20000AB1, bytes([flags2 | 1]))

        self.hook = mu.hook_add(UC_HOOK_MEM_WRITE, on_start, begin=0x40001080, end=0x40001081)

    model = staticmethod(sm.noise_listen)


class Convert(Check):
    entry = 0xB866
    default_cases = 1000
    peripherals = True
    fields = fields(("flags2", 0x20000AB1, "B"), ("mode", 0x20000AB2, "B"), ("afe_ctrl", 0x40001080, "H"),
                    ("afe_1084", 0x40001084, "H"))

    def state(self, cfg):
        r = self.rng
        wait = r.choice([0, 1])
        done = r.choice([0, 1]) if wait else 1
        return dict(flags2=r.randint(0, 255), mode=r.choice([0, 0, 6]) if done else 6,
                    afe_ctrl=r.randint(0, 0xFFFF) & ~4, afe_1084=r.randint(0, 0xFFFF), wait=wait, done=done)

    def before_call(self, mu, st, cfg):
        if st["done"]:
            def on_start(uc, access, address, size, value, data):
                flags2 = uc.mem_read(0x20000AB1, 1)[0]
                uc.mem_write(0x20000AB1, bytes([flags2 | 1]))
            mu.hook_add(UC_HOOK_MEM_WRITE, on_start, begin=0x40001080, end=0x40001081)

    def call_args(self, st):
        return (st["wait"],)

    model = staticmethod(sm.convert)


def random_slot(r):
    rec = [r.randint(0, 255) for _ in range(36)]
    for off in range(0x0A, 0x24, 2):
        v = r.choice([r.randint(-50, 530), r.randint(-300, 300), r.randint(-32768, 32767)])
        rec[off:off + 2] = list(struct.pack("<h", v))
    return rec


class Smooth(Check):
    entry = 0x95A4
    default_cases = 5000
    SLOT = 0x2000093E
    fields = fields(("slot", 0x2000093E, "36B"))

    def image(self):
        return patched(self.base, self.rng, [(0x97, "B", [0, 1]), (0xAC, "H", [160, 64, 1000])])

    def state(self, cfg):
        r = self.rng
        rec = random_slot(r)
        rec[3] = r.choice([1, 1, 2, 5, 127, 200])
        if r.random() < 0.5:
            x, y = r.randint(0, 480), r.randint(0, 480)
            for off, base in ((0x0A, x), (0x0C, y), (0x0E, x), (0x10, y), (0x18, x), (0x1A, y)):
                rec[off:off + 2] = list(struct.pack("<h", base + r.randint(-4, 4)))
            for off in (0x14, 0x16):
                rec[off:off + 2] = list(struct.pack("<h", r.randint(-3, 3)))
        return dict(slot=rec, k=r.choice([3, 5, 8, 8, 9, 9]))

    def call_args(self, st):
        return (self.SLOT, st["k"])

    model = staticmethod(sm.smooth_one)


class SmoothPost(Check):
    entry = 0x1086
    default_cases = 4000
    fields = fields(("slots", 0x2000093E, "216B"), ("touch_count", 0x20000A23, "B"), ("young_limit", 0x20000A49, "B"))

    def image(self):
        return patched(self.base, self.rng, [(0xAE, "H", [64, 0, 16]), (0x97, "B", [0, 1])])

    def state(self, cfg):
        r = self.rng
        slots = []
        for i in range(6):
            rec = random_slot(r)
            rec[0] = r.choice([i, i, i, 0x0F, 7])
            rec[1] = r.choice([3, 0, 3, 1])
            rec[2] = r.choice([0, 1, 0x20])
            rec[3] = r.choice([0, 1, 2, 3, 0x81, 127])
            rec[7] = r.choice([0, 1, 2, 3, 4, 0x80, 0x84, 0x85])
            slots += rec
        return dict(slots=slots, touch_count=r.choice([0, 1, 2, 3]), young_limit=r.choice([1, 1, 2, 3]))

    model = staticmethod(sm.smooth_post_only)


CHECKS = {
    "smooth": (Smooth, "smooth 0x95a4 on one slot record, k = 3, 5, 8, 9, algorithms 13"),
    "trk_smooth_post": (SmoothPost, "flash trk_smooth_post 0x1086 on six random slot records, algorithms 12.5"),
    "convert": (Convert, "convert 0xb866 with a conversion stub (done, timeout, mode-6 abort), algorithms 2.1"),
    "noise_listen": (NoiseListen, "noise_listen 0xcb88 with a conversion stub, algorithms 3"),
    "cb_row": (CbRow, "flash cb_row 0x0e94, algorithms 4"),
    "row_spread_stat": (RowSpread, "flash row_spread_stat 0x025c, algorithms 7.1"),
    "raised_map_counter": (RaisedMap, "flash raised_map_counter 0x04f2, algorithms 7.2"),
    "noise_stat_cm": (NoiseStat, "flash noise_stat_cm 0x068a, algorithms 7.3"),
    "proximity": (Proximity, "flash proximity 0x09fc, algorithms 15"),
    "report_build": (ReportBuild, "report_build 0x894c with point_encode 0x88ce and diag_tail 0x8690, algorithms 16"),
    "ref2_update": (Ref2Update, "ref2_update 0x9fb0 (diag_c < cfg[0x2c]), algorithms 10"),
    "tracker": (Tracker, "flash tracker 0x12e0 with trk_rule 0x1222, trk_smooth_post 0x1086, ROM trk_cost, "
                         "trk_assign, trk_update 0x98ac, smooth 0x95a4; algorithms 12-13"),
    "pin_modes": (PinModes, "pin_mode 0xb75a, rx_pins_mode 0xb524, rx_comp_load 0xb660, reference Pin modes"),
    "frame_period": (FramePeriod, "frame_period 0xd49e, algorithms 17"),
    "drop_weak_cands": (DropWeak, "drop_weak_cands 0xa14c, algorithms 10"),
    "baseline_drift": (Drift, "baseline_drift 0xcee8, algorithms 8"),
    "ref_minus_raw": (RefMinusRaw, "ref_minus_raw 0xd0ba, algorithms 6"),
    "noise_classify": (NoiseClassify, "noise_classify 0xb9d0, algorithms 5"),
}


def main():
    p = argparse.ArgumentParser(description="compare ROM and flash functions with the pseudocode of "
                                            "docs/touch-firmware-algorithms.md, transcribed in signal_models.py")
    p.add_argument("--flash", default=str(DEFAULT_FLASH), help="flash image (7680 bytes)")
    p.add_argument("--rom", default=str(DEFAULT_ROM), help="ROM dump of 0x8000-0xdfff (24576 bytes)")
    p.add_argument("--fault", action="store_true", help="apply the deliberate model error of each check; it must fail")
    p.add_argument("function", choices=sorted(CHECKS) + ["all"])
    p.add_argument("cases", nargs="?", type=int, help="number of random cases (sequences for sequence checks)")
    p.add_argument("seed", nargs="?", type=int, default=1, help="random seed")
    args = p.parse_args()
    flash, rom = load_images(args)
    names = sorted(CHECKS) if args.function == "all" else [args.function]
    failed = 0
    for name in names:
        cls, what = CHECKS[name]
        cases = args.cases or cls.default_cases
        total, bad = cls(flash, rom, random.Random(args.seed), args.fault).run(cases)
        print(f"{name}: {what}: steps {total} mismatches {bad}" + (" (with --fault)" if args.fault else ""))
        failed += bad > 0
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

import copy
import random
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "emu"))

import check_i2c as ci
import check_signal as cs
import detect_model as dm
import signal_models as sm

IRQ3_EXC = 16 + 3
STACK_LOW = 0x20000070
RAM_BASE = 0x20000000
RAM_SIZE = 0x1000


class Stats:
    def __init__(self, name, what):
        self.name, self.what = name, what
        self.calls = self.compared = self.mismatches = self.preempted = self.preempted_mismatch = self.skipped = 0
        self.replayed = 0
        self.examples = []
        self.excluded = []

    def record(self, diffs, preempted, chip, detail=None, replayed=False):
        self.calls += 1
        if preempted:
            self.preempted += 1
            if diffs:
                self.preempted_mismatch += 1
            self.excluded.append({"t_ms": chip.t / 1e9, "changed_by_interrupt": preempted, "fields": diffs})
            return
        self.replayed += replayed
        self.compared += 1
        if diffs:
            self.mismatches += 1
            if len(self.examples) < 3:
                self.examples.append({"t_ms": chip.t / 1e9, "fields": diffs, "detail": detail})

    def row(self):
        return {"check": self.name, "function": self.what, "calls": self.calls, "compared": self.compared,
                "mismatches": self.mismatches, "preempted": self.preempted,
                "preempted_with_difference": self.preempted_mismatch, "skipped": self.skipped,
                "replayed": self.replayed, "examples": self.examples, "excluded": self.excluded}


def read_fields(chip, fields):
    return {f.name: f.read(chip.mu) for f in fields}


def relocated(fields, overrides):
    out = []
    for f in fields:
        if f.name in overrides:
            g = copy.copy(f)
            g.addr = overrides[f.name]
            out.append(g)
        else:
            out.append(f)
    return out


def plant_keep_weak(before, after, cfg):
    for k in ("cand_count", "cands", "peaks"):
        after[k] = copy.deepcopy(before[k])


def plant_hold(before, after, cfg):
    if after["hold"] == 20:
        after["hold"] = 19


def plant_comp_shift(before, after, cfg):
    mode, row = after["args"]
    if mode != 2:
        return
    key = after["key_select"] == 1
    count = cfg[0x07] if key else cfg[0x04]
    table = 0x188 if key else 0x150
    page = bytearray(after["page"])
    for c in range(count):
        v = ((after["comp"][row * cfg[0x04] + c] << 3) | 0xF00) & 0xFFFF
        struct.pack_into("<H", page, cfg.u32(table + 4 * c) - 0x40001000, v)
    after["page"] = list(page)


def plant_last_rx_pin(before, after, cfg):
    (mode,) = after["args"]
    if mode not in sm.RX_PINS_BYTES:
        return
    ptr, mask = sm._pins(cfg, False, after["key_select"] == 1, True)[-1]
    page = bytearray(after["page"])
    for k in (-1, 0, 1, 2):
        a = ptr + k - 0x40001000
        page[a] = (page[a] & ~mask & 0xFF) | (before["page"][a] & mask)
    after["page"] = list(page)


def plant_smooth(before, after, cfg):
    st = copy.deepcopy(before)
    if st["k"] == 9:
        st["k"] = 8
    sm.smooth_one(st, cfg, True)
    after["slot"] = st["slot"]


PLANTS = {"drop_weak_cands": plant_keep_weak, "proximity": plant_hold, "rx_comp_load": plant_comp_shift,
          "rx_pins_mode": plant_last_rx_pin, "smooth": plant_smooth}


class FieldWatch:
    def __init__(self, name, check_cls, flash, rom, fault, ignore=(), entry=None, args=None, fields=None):
        self.plant = PLANTS.get(name) if fault else None
        self.check = check_cls(flash, rom, random.Random(0), fault and self.plant is None)
        self.cfg = sm.Cfg(flash)
        self.fault = fault
        self.entry = entry if entry is not None else check_cls.entry
        self.fields = fields if fields is not None else check_cls.fields
        self.ignore = set(ignore)
        self.name = name
        self.args = args
        self.active = []
        self.stats = Stats(name, f"{self.entry:#06x}")

    def regs(self, chip):
        return [chip.reg(f"r{i}") for i in range(4)]

    def on_entry(self, chip):
        regs = self.regs(chip)
        fields, extra = self.fields, {}
        if self.args:
            fields, extra = self.args(self, chip, regs)
            if fields is None:
                self.stats.skipped += 1
                return None
        st = read_fields(chip, fields)
        st.update(extra)
        token = {"st": st, "fields": fields, "isr": [], "preempted": False}
        self.active.append(token)
        return token

    def isr_enter(self, chip):
        for token in self.active:
            token["isr"].append(read_fields(chip, token["fields"]))

    def isr_leave(self, chip):
        for token in self.active:
            if token["isr"]:
                before = token["isr"].pop()
                now = read_fields(chip, token["fields"])
                changed = [k for k in now if now[k] != before[k]]
                if changed:
                    token["preempted"] = sorted(set(token["preempted"] or []) | set(changed))

    def on_return(self, chip, token):
        if token in self.active:
            self.active.remove(token)
        st, fields = token["st"], token["fields"]
        model_st = copy.deepcopy(st)
        self.check.model(model_st, self.cfg, self.fault and self.plant is None)
        if self.plant is not None:
            self.plant(st, model_st, self.cfg)
        got = read_fields(chip, fields)
        diffs = [f.name for f in fields if f.name not in self.ignore
                 and not self.check.same(f.name, got[f.name], model_st[f.name], model_st)]
        self.stats.record(diffs, token["preempted"], chip)


def cb_row_args(watch, chip, regs):
    row = regs[1]
    if regs[0] != 0x20000668 + 16 * row or not 0x20000000 <= regs[2] < 0x20001000:
        return None, None
    return relocated(watch.check.fields, {"marks": regs[2]}), {"row": row}


def smooth_args(watch, chip, regs):
    if not 0x2000093E <= regs[0] < 0x2000093E + 36 * 6:
        return None, None
    return relocated(watch.check.fields, {"slot": regs[0]}), {"k": regs[1]}


def pin_args(kind, nargs):
    def fn(watch, chip, regs):
        st_extra = {"kind": kind, "args": tuple(regs[:nargs]), "comp": list(chip.read_ram(0x200007D0, 104))}
        return watch.check.fields, st_extra
    return fn


class NoiseListenWatch(FieldWatch):
    def __init__(self, flash, rom, fault, afe):
        super().__init__("noise_listen", cs.NoiseListen, flash, rom, fault, ignore=("page",))
        self.afe = afe
        self.vectors = None
        afe.taps.append(self._tap)

    def _tap(self, kind, rows, results):
        if self.vectors is not None:
            self.vectors.append(results)

    def on_entry(self, chip):
        token = super().on_entry(chip)
        self.vectors = []
        return token

    def isr_leave(self, chip):
        for token in self.active:
            if token["isr"]:
                before = token["isr"].pop()
                now = read_fields(chip, token["fields"])
                changed = [k for k in now if k not in ("page", "flags2") and now[k] != before[k]]
                if changed:
                    token["preempted"] = sorted(set(token["preempted"] or []) | set(changed))

    def on_return(self, chip, token):
        st = token["st"]
        st["vectors"] = self.vectors + [[0] * 8] * 4
        self.vectors = None
        super().on_return(chip, token)


DETECT_RANGES = ((0x20000668, 208), (0x200007D0, 104), (0x20000A1A, 1), (0x20000AD0, 4), (0x20000ABC, 4),
                 (0x20000A1D, 1), (0x20000A5D, 1), (0x20000A2C, 2), (0x20000A1F, 1), (0x2000090E, 12),
                 (0x2000091A, 36))


def snapshot_ranges(chip, ranges):
    out = {f"{a:#010x}": chip.read_ram(a, n) for a, n in ranges}
    out["flags.2"] = chip.read_ram(0x20000AB0, 1)[0] & 4
    return out


class DetectWatch:
    def __init__(self, flash, rom, fault):
        self.cfg = dm.Cfg(flash)
        self.fault = fault
        self.stats = Stats("detect_core", "0xae7c")
        self.active = []

    def isr_enter(self, chip):
        for token in self.active:
            token["isr"].append(snapshot_ranges(chip, DETECT_RANGES))

    def isr_leave(self, chip):
        for token in self.active:
            if token["isr"]:
                before = token["isr"].pop()
                now = snapshot_ranges(chip, DETECT_RANGES)
                changed = [k for k in now if now[k] != before[k]]
                if changed:
                    token["preempted"] = sorted(set(token["preempted"] or []) | set(changed))

    def on_entry(self, chip):
        if chip.reg("r0") != 0:
            self.stats.skipped += 1
            return None
        rows, cols = self.cfg[0x06], self.cfg[0x05]
        raw = struct.unpack("<104h", chip.read_ram(0x20000668, 208))
        comp = list(chip.read_ram(0x200007D0, 104))
        m = [[raw[r * cols + c] for c in range(cols)] for r in range(rows)]
        cm = [[comp[r * cols + c] for c in range(cols)] for r in range(rows)]
        det_thr = chip.read_ram(0x20000A1A, 1)[0]
        mask12 = struct.unpack("<I", chip.read_ram(0x20000AD0, 4))[0]
        edge_slot = struct.unpack("<I", chip.read_ram(0x20000ABC, 4))[0] != 0
        st = dm.State()
        st.quiet = chip.read_ram(0x20000A1D, 1)[0]
        st.diag_c = chip.read_ram(0x20000A5D, 1)[0]
        st.diag_a = struct.unpack("<H", chip.read_ram(0x20000A2C, 2))[0]
        dm.detect_core(m, cm, det_thr, mask12, self.cfg, st, edge_slot)
        if self.fault:
            for i in st.cands:
                x, y, amp = st.cands[i]
                st.cands[i] = (x + 1, y, amp)
        token = {"model": (st, cm, rows, cols), "isr": [], "preempted": None}
        self.active.append(token)
        return token

    def on_return(self, chip, token):
        if token in self.active:
            self.active.remove(token)
        st, cm, rows, cols = token["model"]
        flags = chip.read_ram(0x20000AB0, 1)[0] & 4
        count = chip.read_ram(0x20000A1F, 1)[0]
        quiet = chip.read_ram(0x20000A1D, 1)[0]
        comp = list(chip.read_ram(0x200007D0, 104))
        diffs = []
        if flags != (st.flags & 4):
            diffs.append("flags")
        if count != st.cand_count:
            diffs.append("cand_count")
        if quiet != st.quiet:
            diffs.append("quiet")
        if comp[:rows * cols] != [v for row in cm for v in row]:
            diffs.append("comp")
        for i in range(min(count, st.cand_count)):
            if struct.unpack("<HHH", chip.read_ram(0x2000091A + 6 * i, 6)) != tuple(st.cands[i]):
                diffs.append(f"cand{i}")
            if tuple(chip.read_ram(0x2000090E + 2 * i, 2)) != tuple(st.peaks[i]):
                diffs.append(f"peak{i}")
        self.stats.record(diffs, token["preempted"], chip)


class I2cWatch:
    def __init__(self, flash, rom, fault, system):
        self.system = system
        self.code = bytes(system.chip.image)
        self.fault = fault
        self.lay = ci.Layout(0x20000010, 0x2000000C, 0x2000006C)
        self.stats = Stats("i2c_slave", "irq4 0x014a, 0x0d58 per event")
        self.active = []

    def isr_enter(self, chip):
        for token in self.active:
            token["isr"].append((chip.read_ram(RAM_BASE, RAM_SIZE), len(chip.io_trace or [])))

    def isr_leave(self, chip):
        for token in self.active:
            if token["isr"]:
                ram0, io0 = token["isr"].pop()
                ram1 = chip.read_ram(RAM_BASE, RAM_SIZE)
                lo, hi = STACK_LOW - RAM_BASE, token["sp"] - RAM_BASE
                for i, (x, y) in enumerate(zip(ram0, ram1)):
                    if x != y and not lo <= i < hi:
                        token["delta"][i] = y
                token["io_skip"].append((io0, len(chip.io_trace or [])))

    def on_entry(self, chip):
        ev = self.system.i2c.event
        if ev is None:
            self.stats.skipped += 1
            return None
        ram = chip.read_ram(RAM_BASE, RAM_SIZE)
        periph = {ci.I2C_CTRL: self.system.i2c.get(ci.I2C_CTRL, 2),
                  ci.TIMER_CTRL: self.system.timer.get(ci.TIMER_CTRL, 2),
                  ci.SYS_CTRL: self.system.sysblock.get(ci.SYS_CTRL, 4)}
        mem = ci.Memory(self.code, ram, periph, status=ev["status"], data=ev["data"])
        path = []
        result = ci.irq4_i2c(mem, self.lay, True, "seed" if self.fault else None, path)
        chip.io_trace = []
        token = {"mem": mem, "result": result, "sp": chip.reg("sp"), "path": path, "isr": [], "delta": {},
                 "io_skip": []}
        self.active.append(token)
        return token

    def on_return(self, chip, token):
        if token in self.active:
            self.active.remove(token)
        mem, result, sp, path = token["mem"], token["result"], token["sp"], token["path"]
        trace, chip.io_trace = chip.io_trace or [], None
        if result == "reset":
            self.stats.skipped += 1
            return
        expected = bytearray(mem.ram)
        conflict = []
        if token["delta"]:
            touched = set()
            for e in mem.log:
                if RAM_BASE <= e[1] < RAM_BASE + RAM_SIZE:
                    touched.update(range(e[1] - RAM_BASE, e[1] - RAM_BASE + e[2]))
            for i, v in token["delta"].items():
                if i in touched:
                    conflict.append(hex(RAM_BASE + i))
                else:
                    expected[i] = v
            skip = set()
            for a, b in token["io_skip"]:
                skip.update(range(a, b))
            trace = [w for k, w in enumerate(trace) if k not in skip]
        got_ram = chip.read_ram(RAM_BASE, RAM_SIZE)
        lo = STACK_LOW - RAM_BASE
        hi = sp - RAM_BASE
        diffs = []
        ram_a = got_ram[:lo] + got_ram[hi:]
        ram_b = bytes(expected[:lo]) + bytes(expected[hi:])
        if ram_a != ram_b:
            at = [hex(RAM_BASE + (i if i < lo else i - lo + hi)) for i, (x, y) in enumerate(zip(ram_a, ram_b))
                  if x != y][:6]
            diffs.append(f"ram {at}")
        want = [(e[1], e[2], e[3]) for e in mem.log if e[0] == "W" and e[1] >= 0x40000000]
        if trace != want:
            diffs.append(f"io writes {trace[:6]} != {want[:6]}")
        self.stats.record(diffs, conflict or None, chip, detail="/".join(path), replayed=bool(token["delta"]))


FIELD_CHECKS = [
    ("frame_period", cs.FramePeriod, {}),
    ("drop_weak_cands", cs.DropWeak, {}),
    ("baseline_drift", cs.Drift, {}),
    ("ref_minus_raw", cs.RefMinusRaw, {}),
    ("noise_classify", cs.NoiseClassify, {}),
    ("row_spread_stat", cs.RowSpread, {}),
    ("raised_map_counter", cs.RaisedMap, {}),
    ("noise_stat_cm", cs.NoiseStat, {}),
    ("proximity", cs.Proximity, {}),
    ("report_build", cs.ReportBuild, {}),
    ("ref2_update", cs.Ref2Update, {}),
    ("trk_smooth_post", cs.SmoothPost, {}),
    ("tracker", cs.Tracker, {}),
    ("cb_row", cs.CbRow, {"args": cb_row_args}),
    ("smooth", cs.Smooth, {"args": smooth_args}),
]

PIN_CHECKS = [("pin_mode", 0xB75A, 3), ("rx_pins_mode", 0xB524, 1), ("rx_comp_load", 0xB660, 2)]


def attach(system, fault=False, only=None):
    chip = system.chip
    flash, rom = system.flash, system.rom
    watches = []

    def on_event(kind, t, data):
        if kind == "exception":
            for w in watches:
                if data.get("tail_chain") and hasattr(w, "isr_leave"):
                    w.isr_leave(chip)
                if hasattr(w, "isr_enter"):
                    w.isr_enter(chip)
        elif kind == "exception_return":
            for w in watches:
                if hasattr(w, "isr_leave"):
                    w.isr_leave(chip)

    chip.listen(on_event)
    for name, cls, kw in FIELD_CHECKS:
        if only and name not in only:
            continue
        watches.append(FieldWatch(name, cls, flash, rom, fault, **kw))
    for name, entry, nargs in PIN_CHECKS:
        if only and name not in only:
            continue
        watches.append(FieldWatch(name, cs.PinModes, flash, rom, fault, entry=entry, args=pin_args(name, nargs)))
    if not only or "noise_listen" in only:
        watches.append(NoiseListenWatch(flash, rom, fault, system.afe))
    if not only or "detect_core" in only:
        w = DetectWatch(flash, rom, fault)
        w.entry = 0xAE7C
        watches.append(w)
    if not only or "i2c_slave" in only:
        w = I2cWatch(flash, rom, fault, system)
        w.entry = struct.unpack_from("<I", flash, 0x50)[0] & ~1
        watches.append(w)
    for w in watches:
        chip.add_call_watch(w.entry, w)
    return watches

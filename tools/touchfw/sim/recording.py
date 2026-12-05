from chip import MS, US

RESET_HOLD = 10 * MS
QUIET = 60 * MS
SUSPECT_PAUSE = 100 * MS
REPORT_MIN = 150 * MS
REPORT_MAX = 800 * MS
LATE_ENTRY = 400 * MS
RESTORE_READ = 600 * MS
DUMP_FALL = 400 * MS
STUCK = 1000 * MS
SNAP_WAIT = 1000 * MS
FAST_FALL = 10 * MS
GUARD_GAP = 1000 * MS
FRAME4_COUNTER = 5
NODES = 104
INFO_REGS = (0xD1F4, 0xD1F8, 0xD1FC, 0xD200, 0xD204, 0xD208, 0xD20C)
SCHEDULES = ("0", "0t", "1", "4", "5", "15", "415")
ERRNO_NACK = 121
ERRNO_TIMEOUT = 110

BATCH_U = ([("reset",)] + [("record", "4", 10, 1, "early" if k % 2 == 0 else "late") for k in range(10)]
           + [("record", "1", 10, 300, "early", "frame4-repeats", 2), ("record", "15", 120, 1000, "late"),
              ("record", "1", 200, 2000, "late"), ("record", "0", 60, 0, "none"), ("reset",)])
BATCH_SHORT = [("reset",), ("record", "4", 10, 1, "early"), ("record", "4", 10, 1, "late"),
               ("record", "1", 3, 40, "early"), ("record", "15", 120, 24, "late"), ("record", "415", 120, 12, "early"),
               ("record", "0", 2, 0, "none"), ("reset",)]
BATCHES = {"U": BATCH_U, "short": BATCH_SHORT}
TWIN_RUNS = [("record", "4", 10, 1, "early"), ("record", "4", 10, 1, "late"), ("record", "1", 60, 30, "early"),
             ("record", "15", 120, 60, "late"), ("record", "0", 10, 0, "none")]
TWIN_SNAP_RUNS = [("record", "4", 10, 1, "late"), ("record", "4", 10, 1, "early")]
TWIN_SETS = [
    ("pS-zero", "S", {"trigger": "H-a", "ram_policy": "zero"}, TWIN_RUNS),
    ("pS-stop", "S", {"trigger": "H-a", "ram_policy": "zero", "stop_event": True}, TWIN_RUNS),
    ("pS-hb", "S", {"trigger": "H-b", "ram_policy": "zero"}, TWIN_RUNS),
    ("pS-rand1", "S", {"trigger": "H-a", "ram_policy": "random", "ram_seed": 1}, TWIN_RUNS),
    ("pS-rand3", "S", {"trigger": "H-a", "ram_policy": "random", "ram_seed": 3}, TWIN_RUNS),
    ("pS-snap", "S", {"trigger": "H-a", "ram_policy": "zero"}, TWIN_SNAP_RUNS),
    ("p0-zero", "vendor", {"trigger": "H-a", "ram_policy": "zero"}, TWIN_RUNS),
    ("p0-retained", "vendor", {"trigger": "H-a", "ram_policy": "kept"}, TWIN_RUNS),
    ("p0-stop", "vendor", {"trigger": "H-a", "ram_policy": "kept", "stop_event": True}, TWIN_RUNS),
    ("p0-hb", "vendor", {"trigger": "H-b", "ram_policy": "kept"}, TWIN_RUNS),
    ("p0-rand1", "vendor", {"trigger": "H-a", "ram_policy": "random", "ram_seed": 1}, TWIN_RUNS),
    ("p0-rand2", "vendor", {"trigger": "H-a", "ram_policy": "random", "ram_seed": 2}, TWIN_RUNS),
]


def ns(t_ps):
    return t_ps // 1000


def ms(t_ps):
    return round(t_ps / MS, 4)


def zero(b, lo, hi):
    return not any(b[lo:hi + 1])


def classify(b):
    if all(x == 0xA5 for x in b):
        return -1, 0
    if len(b) == 152:
        if bytes(b[104:107]) == b"\xb4\x00\x40":
            return 4, 0
        if zero(b, 104, 151):
            return 1, 0
        if bytes(b[103:106]) == b"\xb4\x00\x40":
            return 4, 1
        return (1, 1) if zero(b, 103, 150) else (-1, 1)
    small = sum(1 for x in b[:NODES - 1] if x <= 2 or x >= 253)
    if zero(b, 208, 210):
        return (1 if zero(b, 104, 207) and small < 90 else 5), 0
    if zero(b, 207, 209):
        return (1 if zero(b, 103, 206) and small < 90 else 5), 1
    return -1, 1


def errno_of(tr):
    return ERRNO_TIMEOUT if tr["error"] == "timeout" else ERRNO_NACK


class RecTool:
    def __init__(self, runner):
        self.runner = runner
        self.chip = runner.chip
        self.out = []
        self.records = []
        self.seen = -1
        self.int_edge = 0
        self.quiet_until = 0
        self.release = 0
        self.runs = []
        self.clear()

    def clear(self):
        self.last = self.counter_value = 0
        self.have_last = False
        self.bad = self.dumps = self.misses = self.framing = self.touch = self.shift = self.shift_logged = 0
        self.frame4 = False
        self.rc = 0
        self.nbase = 0
        self.base = [[0] * NODES for _ in range(10)]
        self.median = [0] * NODES
        self.end = 0
        self.expect = []
        self.snapshots = 0

    def now(self):
        return self.chip.event_now()

    def emit(self, *fields):
        self.out.append(" ".join(str(f) for f in fields))

    def record(self, *fields):
        self.records.append(fields)

    def note(self, what, value):
        self.emit("V", ns(self.now()), what, value)
        self.record("V", self.now(), what, value)

    def observe(self):
        level = self.runner.level()
        if level != self.seen:
            self.seen = level
            self.int_edge = self.now()
            self.emit("R" if level else "F", ns(self.int_edge))
        return level

    def wait_level(self, level, until):
        while True:
            if self.observe() == level:
                return True
            if self.now() >= until:
                return False
            yield ("edge", "rise" if level else "fall", until)

    def pause_until(self, until):
        while self.now() < until:
            level = self.observe()
            yield ("edge", "fall" if level else "rise", until)
        self.observe()

    def xfer(self, messages):
        if self.now() < self.quiet_until:
            yield ("until", self.quiet_until)
        tr = yield ("xfer", messages)
        return tr

    def wr(self, data):
        tr = yield from self.xfer([("w", list(data))])
        return tr

    def rd(self, reg, n):
        tr = yield from self.wr([reg >> 8, reg & 0xFF])
        if not tr["ok"]:
            return tr, None
        tr = yield from self.xfer([("r", n)])
        return tr, (bytes(tr["reads"][0]) if tr["ok"] else None)

    def reset(self, quiet):
        t_assert = self.now()
        yield ("reset", RESET_HOLD)
        self.release = self.now()
        self.emit("Z", ns(self.release), "reset")
        self.record("Z", t_assert, self.release)
        self.quiet_until = self.release + quiet
        self.have_last = False
        self.bad = 0

    def read_counter(self):
        t0 = self.now()
        tr, b = yield from self.rd(0xD040, 11)
        if b is None:
            self.emit("X", ns(t0), "d040", errno_of(tr))
            self.record("X", t0, "d040")
            return None
        t1 = self.now()
        c = int.from_bytes(b[0:4], "big")
        ok = ((0xA5 + b[0] + b[1] + b[2] + b[3]) & 0xFFFF) == ((b[4] << 8) | b[5])
        self.emit("C", ns(t0), ns(t1), c, "ok" if ok else "BAD", f"{b[6]:02x}", int.from_bytes(b[7:11], "little"))
        self.record("C", t0, t1, b.hex())
        return c, ok

    def suspect(self, why):
        ref = self.last if self.have_last else 0
        self.emit("U", ns(self.now()), why)
        self.record("U", self.now(), why)
        self.quiet_until = self.now() + SUSPECT_PAUSE
        yield from self.pause_until(self.quiet_until)
        r = yield from self.read_counter()
        if r is None or not r[1] or r[0] < ref:
            self.rc = 8
            return 8
        self.last = self.counter_value = r[0]
        self.have_last = True
        self.bad = 0
        return 0

    def track(self):
        r = yield from self.read_counter()
        if r is None:
            rc = yield from self.suspect("nack")
            return rc
        c, ok = r
        if not ok:
            self.bad += 1
            if self.bad >= 2:
                rc = yield from self.suspect("bad")
                return rc
            return 0
        if self.have_last and c < self.last:
            rc = yield from self.suspect("step")
            return rc
        self.last = self.counter_value = c
        self.have_last = True
        self.bad = 0
        return 0

    def mode_cmd(self, code):
        for _ in range(3):
            t = self.now()
            level = self.runner.level()
            tr = yield from self.wr([0xD1, code])
            self.emit("K", ns(t), f"d1{code:02x}", "sent" if tr["ok"] else "ERR")
            self.record("K", t, code, level, tr["ok"])
            if tr["ok"]:
                return 0
            if (yield from self.suspect("nack")):
                return -1
        self.rc = 7
        return -1

    def touch_nodes(self, mode, b, shift):
        n = 0
        for i in range(shift, NODES):
            if mode == 5:
                v = b[i - shift] | (b[NODES + i - shift] << 8)
                v = v - 0x10000 if v & 0x8000 else v
                n += v >= 37 or v <= -37
            elif self.nbase == 10:
                d = b[i - shift] - self.median[i]
                n += d >= 24 or d <= -24
        if mode == 1 and self.nbase < 10:
            for i in range(shift, NODES):
                self.base[self.nbase][i] = b[i - shift]
            self.nbase += 1
            if self.nbase == 10:
                for i in range(NODES):
                    v = sorted(self.base[k][i] for k in range(10))
                    self.median[i] = (v[4] + v[5]) // 2
        return n

    def dump(self, mode, length):
        if self.observe() != 1:
            self.emit("M", ns(self.now()))
            self.record("M", self.now())
            self.misses += 1
            if self.misses >= 10:
                self.rc = 7
            return self.rc, 0
        t0 = self.now()
        tr = yield from self.wr([0x80, 0x01])
        if not tr["ok"]:
            self.emit("X", ns(t0), "req", errno_of(tr))
            yield from self.wait_level(0, self.now() + STUCK)
            rc = yield from self.suspect("nack")
            return rc, 0
        t1 = self.now()
        tr = yield from self.xfer([("r", length)])
        if not tr["ok"]:
            self.emit("X", ns(t1), "read", errno_of(tr))
            yield from self.wait_level(0, self.now() + STUCK)
            rc = yield from self.suspect("nack")
            return rc, 0
        b = bytes(tr["reads"][0])
        t2 = self.now()
        tf = 0
        if (yield from self.wait_level(0, t2 + DUMP_FALL)):
            tf = self.int_edge
        cls, shift = classify(b)
        shown = cls if cls > 0 else 0
        self.emit("P", shown, ns(t0), ns(t1), ns(t2), ns(tf) if tf else 0, length, b.hex())
        entry = {"t": self.now(), "cls": shown, "t0": t0, "t1": t1, "t2": t2, "tf": tf, "len": length, "hex": b.hex(),
                 "shift": shift, "mode": mode, "counter": None}
        self.record("P", entry)
        self.misses = 0
        actual = 0
        if not tf and not (yield from self.wait_level(0, t2 + STUCK)):
            self.rc = 6
            return 6, 0
        if cls < 0:
            self.note("framing", mode)
            self.framing += 1
            if self.framing >= 3:
                self.rc = 5
        else:
            self.framing = 0
            actual = cls
            if cls != mode:
                self.note("eaten", mode)
            if shift and not self.shift_logged:
                self.note("shift1", cls)
            self.shift_logged += shift
            self.shift += shift
            if (bool(tf) and tf - t2 < FAST_FALL) != bool(shift) and length == (152 if cls == 4 else 270):
                self.note("stopmodel", cls)
            if cls != 4 and length == 270 and not 37 <= b[211 - shift] <= 80:
                self.note("detect_thr", b[211 - shift])
            n = 0 if cls == 4 or length != 270 else self.touch_nodes(cls, b, shift)
            if n:
                self.touch += 1
                self.emit("W", ns(self.now()), "nodes", n)
                self.record("W", self.now(), "nodes", n)
            if cls != 4 and length == 270:
                self.dumps += 1
            if cls == 4:
                self.snapshots += 1
        if self.rc:
            return self.rc, actual
        self.counter_value = 0
        if (yield from self.track()):
            return self.rc, actual
        entry["counter"] = self.counter_value
        self.expect.append({"mode": actual, "shift": shift, "len": length, "frame": self.counter_value - 1})
        if actual == 1 and length == 270 and self.counter_value == FRAME4_COUNTER:
            self.frame4 = True
        return 0, actual

    def report(self, touch):
        t0 = self.now()
        tr, b = yield from self.rd(0xD000, 28)
        if b is None:
            self.emit("X", ns(t0), "report", errno_of(tr))
            rc = yield from self.suspect("nack")
            return rc
        t1 = self.now()
        self.emit("D", ns(t0), ns(t1), b.hex())
        self.record("D", t0, t1, b.hex())
        tr = yield from self.wr([0xD0, 0x00, 0xAB])
        if not tr["ok"]:
            self.emit("A", ns(self.now()), "ERR")
            rc = yield from self.suspect("nack")
            return rc
        self.emit("A", ns(self.now()), "sent")
        self.record("A", self.now(), True)
        if touch and ((b[5] & 0x7F) or self.int_edge > self.release + REPORT_MAX):
            self.touch += 1
            self.emit("W", ns(self.now()), "report", b[5] & 0x7F)
            self.record("W", self.now(), "report", b[5] & 0x7F)
        return 0

    def restore(self):
        saved = self.rc, self.touch
        yield from self.reset(QUIET)
        yield from self.pause_until(self.release + REPORT_MIN)
        if (yield from self.wait_level(0, self.release + RESTORE_READ)):
            yield from self.report(False)
        else:
            self.note("norelease", 0)
        good = True
        values = []
        for i in range(3):
            yield from self.pause_until(self.release + RESTORE_READ + i * 100 * MS)
            r = yield from self.read_counter()
            if r is None or not r[1] or r[0] >= 200 or (i and r[0] < values[-1] + 5):
                good = False
            values.append(r[0] if r else 0)
        self.rc, self.touch = saved
        self.emit("T", ns(self.now()), ns(self.now()), "restore", "ok" if good else "FAIL")
        return 0 if good else 4

    def first_offer(self, code, need_end):
        if (yield from self.mode_cmd(code)):
            return -1
        limit = self.now() + STUCK + REPORT_MAX
        if self.observe() == 0:
            if not need_end:
                return 0
            if not (yield from self.wait_level(1, min(limit, self.end))):
                return -1
        if not (yield from self.wait_level(0, limit)):
            self.rc = 6
            return -1
        return 0

    def snapshot(self):
        for _ in range(2):
            if (yield from self.mode_cmd(0x0C)):
                return -1
            if not (yield from self.wait_level(1, self.now() + SNAP_WAIT)):
                self.note("nosnap", 4)
                return 0
            rc, actual = yield from self.dump(4, 152)
            if rc or actual == 4:
                return self.rc
        return 0

    def loop0(self, timed):
        period = 200 * MS if timed else 100 * MS
        nxt = self.now() + period
        handled = self.observe() == 0
        while not self.rc and self.now() < self.end:
            level = self.observe()
            if level == 0 and not handled:
                handled = True
                if (yield from self.report(True)):
                    break
                if not timed:
                    if (yield from self.track()):
                        break
                    nxt = self.now() + period
            elif level == 1:
                handled = False
            if self.now() >= nxt:
                if (yield from self.track()):
                    break
                nxt = self.now() + period
            level = self.observe()
            yield ("edge", "fall" if level else "rise", min(nxt, self.end))

    def loop_dump(self, sched, maxd):
        mode = 5 if sched == "5" else 1
        if sched in ("4", "415"):
            if (yield from self.first_offer(0x0A, True)):
                return
            if (yield from self.snapshot()) or sched == "4":
                return
            if (yield from self.mode_cmd(0x0A)):
                return
        elif (yield from self.first_offer(0x0D if sched == "5" else 0x0A, False)):
            return
        while not self.rc and self.dumps < maxd and self.now() < self.end:
            before = self.dumps
            if not (yield from self.wait_level(1, self.end)):
                break
            rc, actual = yield from self.dump(mode, 270)
            if rc:
                break
            if actual in (1, 5):
                mode = actual
            if sched in ("15", "415") and self.dumps > before:
                if (yield from self.mode_cmd(0x0D if mode == 1 else 0x0A)):
                    break
                mode = 5 if mode == 1 else 1
        if self.rc:
            return
        if not (yield from self.wait_level(0, self.now() + SNAP_WAIT)):
            self.note("nosnap", 4)
        else:
            yield from self.snapshot()

    def reason(self, maxd):
        return {5: "framing", 6: "stuck", 7: "misses", 8: "chipreset"}.get(
            self.rc, "count" if maxd and self.dumps >= maxd else "cap")

    def record_run(self, sched, cap, maxd, entry):
        if sched not in SCHEDULES:
            raise ValueError(f"unknown schedule {sched}")
        self.clear()
        self.emit("T", ns(self.now()), ns(self.now()), "start", "record", sched, cap, maxd, entry)
        yield from self.reset(QUIET)
        yield from self.pause_until(self.release + QUIET)
        c = None
        for _ in range(5):
            r = yield from self.read_counter()
            if r is not None and r[1]:
                c = r[0]
                break
            yield ("sleep", 2 * MS)
        if c is None:
            self.emit("T", ns(self.now()), ns(self.now()), "end", "notapp", 0, "touch=0", "shift1=0", "frame4=no")
            rc = yield from self.restore()
            return 4 if rc else 3
        self.last = c
        self.have_last = True
        if entry != "early":
            yield from self.pause_until(self.release + REPORT_MIN)
            if (yield from self.wait_level(0, self.release + REPORT_MAX)):
                yield from self.report(False)
            else:
                self.note("norelease", 0)
            yield from self.pause_until(self.release + LATE_ENTRY)
        self.end = self.now() + cap * 1000 * MS
        if not self.rc:
            if sched in ("0", "0t"):
                yield from self.loop0(sched == "0t")
            else:
                yield from self.loop_dump(sched, maxd)
        self.emit("T", ns(self.now()), ns(self.now()), "end", self.reason(maxd), self.dumps, f"touch={self.touch}",
                  f"shift1={self.shift}", f"frame4={'yes' if self.frame4 else 'no'}")
        rc = yield from self.restore()
        return 4 if rc else self.rc

    def reset_info(self):
        t_assert = self.now()
        yield ("reset", RESET_HOLD)
        self.record("Z", t_assert, self.now())
        self.quiet_until = 0
        yield ("sleep", 60 * MS)
        self.emit("after reset:")
        tr = yield from self.wr([0xD1, 0x01])
        self.record("K", tr["t0"], 0x01, self.runner.level(), tr["ok"])
        if not tr["ok"]:
            return 1
        yield ("sleep", 10 * MS)
        rc = 0
        for reg in INFO_REGS:
            tr, b = yield from self.rd(reg, 4)
            if b is None:
                self.emit(f"{reg:04x}", "ERR")
                rc = 1
                continue
            self.emit(f"{reg:04x}", *(f"{x:02x}" for x in b))
            self.record("I", self.now(), f"{reg:04x}", b.hex())
        tr = yield from self.wr([0xD1, 0x09])
        self.record("K", tr["t0"], 0x09, self.runner.level(), tr["ok"])
        return rc if tr["ok"] else 1

    def batch(self, runs, gap_ps=GUARD_GAP):
        for spec in runs:
            repeats = spec[6] if len(spec) > 6 and spec[5] == "frame4-repeats" else 0
            for attempt in range(repeats + 1):
                start = len(self.records)
                out_start = len(self.out)
                t_start = self.now()
                if spec[0] == "reset":
                    self.clear()
                    rc = yield from self.reset_info()
                    run = ["reset", 0, 0, "none"]
                else:
                    sched, cap, maxd, entry = spec[1:5]
                    rc = yield from self.record_run(sched, cap, maxd, entry)
                    run = [sched, cap * 1000, maxd, entry]
                self.record("END", self.now(), rc)
                self.runs.append({"run": run, "tool": spec[0], "rc": rc, "t_start": t_start, "t_end": self.now(),
                                  "records": (start, len(self.records)), "out": (out_start, len(self.out)),
                                  "expect": {"dumps": self.dumps, "snapshots": self.snapshots, "shift1": self.shift,
                                             "frame4": self.frame4, "touch": self.touch, "per_dump": self.expect}})
                yield ("sleep", gap_ps)
                if spec[0] != "record" or self.frame4:
                    break


def batch_program(runner, prog, runs, tool_box):
    tool = RecTool(runner)
    tool_box.append(tool)
    yield from tool.batch(runs)


def trace_json(system, tool, image_name, image_sha):
    opts = dict(system.options)
    opts["ram"] = opts["ram_policy"]
    runs = []
    edges = system.int_edges
    for run in tool.runs:
        lo, hi = run["records"]
        records = tool.records[lo:hi]
        z0 = next((r[1] for r in records if r[0] == "Z"), run["t_start"])
        lines = []
        for r in records:
            tag = r[0]
            if tag == "Z":
                lines.append([ms(r[1]), "Z"])
            elif tag == "K":
                lines.append([ms(r[1]), "K", r[2], r[3], r[4]])
            elif tag == "C":
                lines.append([ms(r[2]), "C", r[3], ms(r[1]), ms(r[2])])
            elif tag == "P":
                e = r[1]
                lines.append([ms(e["t"]), "P", e["cls"], ms(e["t0"]), ms(e["t1"]), ms(e["t2"]), e["len"], e["hex"],
                              ms(e["tf"]) if e["tf"] else 0, e["shift"], e["mode"]])
            elif tag == "D":
                lines.append([ms(r[2]), "D", ms(r[1]), ms(r[2]), r[3]])
            elif tag == "END":
                lines.append([ms(r[1]), "END", r[2]])
            else:
                lines.append([ms(r[1]), tag] + list(r[2:]))
        for t, level in edges:
            if run["t_start"] <= t <= run["t_end"]:
                lines.append([ms(t), "R" if level else "F"])
        lines.sort(key=lambda x: x[0])
        transactions = []
        for tr in system.host.transactions:
            if tr["t0"] is None or not run["t_start"] <= tr["t0"] <= run["t_end"]:
                continue
            for kind, data in tr["messages"]:
                transactions.append([ms(tr["t0"] - z0), ms(tr["t1"] - z0), kind,
                                     bytes(data).hex() if kind == "w" else data, tr["ok"]])
            if tr["reads"]:
                transactions[-1].append(bytes(tr["reads"][0]).hex())
        levels = [[ms(t - z0), level] for t, level in edges if run["t_start"] <= t <= run["t_end"]]
        runs.append({"run": run["run"], "tool": run["tool"], "rc": run["rc"], "lines": lines,
                     "transactions": transactions, "int": levels, "expect": run["expect"],
                     "output": tool.out[run["out"][0]:run["out"][1]]})
    return {"format": 2, "image": image_name, "image_sha256": image_sha, "opts": opts, "runs": runs}


def run_batch(system, runs, step_ms=1000):
    box = []
    prog = system.host.start("rec", batch_program, runs=runs, tool_box=box)
    while not prog.done and not system.chip.stopped:
        system.run_ms(system.chip.t / MS + step_ms)
    return box[0]


def parse_runs(text):
    runs = []
    for item in text.split(";"):
        f = item.split(",")
        if f[0] == "reset":
            runs.append(("reset",))
        else:
            runs.append(("record", f[0], int(f[1]), int(f[2]), f[3]))
    return runs

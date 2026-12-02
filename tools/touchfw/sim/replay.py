#!/usr/bin/env python3
import argparse
import bisect
import gzip
import json
import os
import statistics
import sys

ROWS, COLS = 13, 8
NODES = ROWS * COLS
DUMP_LEN = {1: 270, 5: 270, 4: 152}
SNAPSHOT_HEAD = bytes((0xB4, 0x00, 0x40))


class Dump:
    __slots__ = ("mode", "req_start", "req_end", "read_end", "fall", "length", "raw", "data", "shifted",
                 "aligned", "counter", "frame", "run")

    def __init__(self, mode, req_start, req_end, read_end, fall, length, raw, run):
        self.mode, self.req_start, self.req_end, self.read_end = mode, req_start, req_end, read_end
        self.fall, self.length, self.raw, self.run = fall, length, raw, run
        self.counter = self.frame = None
        self.aligned, self.shifted, self.data = align(mode, raw)


class Run:
    def __init__(self, start_line):
        self.start = start_line
        self.end = None
        self.dumps = []
        self.reports = []
        self.counters = []
        self.edges = []
        self.events = []

    @property
    def schedule(self):
        f = self.start
        return f[4] if len(f) > 4 else None


def zeros(data, a, b):
    return len(data) > b and all(v == 0 for v in data[a:b + 1])


def align(mode, raw):
    if mode in (1, 5):
        lo, hi = (104, 210) if mode == 1 else (208, 210)
        if zeros(raw, lo, hi):
            return True, False, list(raw[:DUMP_LEN[mode]])
        if zeros(raw, lo - 1, hi - 1):
            return True, True, [None] + list(raw[:DUMP_LEN[mode] - 1])
        return False, False, None
    if mode == 4:
        if raw[104:107] == SNAPSHOT_HEAD:
            return True, False, list(raw[:DUMP_LEN[4]])
        if raw[103:106] == SNAPSHOT_HEAD:
            return True, True, [None] + list(raw[:DUMP_LEN[4] - 1])
        return False, False, None
    return False, False, None


def grid(values):
    return [list(values[r * COLS:(r + 1) * COLS]) for r in range(ROWS)]


def s16(lo, hi):
    if lo is None or hi is None:
        return None
    v = lo | (hi << 8)
    return v - 0x10000 if v & 0x8000 else v


def decode(d):
    if not d.aligned:
        return None
    b = d.data
    if d.mode == 1:
        return {"mode": 1, "hist1": grid(b[0:104]), "diag": b[208:212], "detect_thr": b[211], "stats": b[212:254],
                "listen_noise": b[254:262], "listen_mean": b[262:270]}
    if d.mode == 5:
        diff = [s16(b[i], b[104 + i]) for i in range(NODES)]
        return {"mode": 5, "diff": grid(diff), "diag": b[208:212], "detect_thr": b[211], "stats": b[212:254],
                "listen_noise": b[254:262], "listen_mean": b[262:270]}
    if d.mode == 4:
        comp = b[0:104]
        return {"mode": 4, "comp_map": grid([None if v is None else v & 0x3F for v in comp]),
                "comp_flags": grid([None if v is None else v >> 6 for v in comp]), "snapshot": b[104:115],
                "extra": b[115:123], "line_cal": b[123:136], "listen_noise": b[136:144], "listen_mean": b[144:152]}
    return None


def open_text(path):
    return gzip.open(path, "rt") if path.endswith(".gz") else open(path)


def parse_lines(lines):
    runs = []
    run = None
    pending = []
    for line in lines:
        f = line.split()
        if not f:
            continue
        tag = f[0]
        if tag == "T" and len(f) > 3 and f[3] == "start":
            run = Run(f)
            runs.append(run)
            pending = []
            continue
        if run is None:
            run = Run(["T", "0", "0", "start", "unknown"])
            runs.append(run)
        if tag == "T" and len(f) > 3 and f[3] == "end":
            run.end = f
        elif tag == "P" and len(f) >= 8:
            d = Dump(int(f[1]), int(f[2]), int(f[3]), int(f[4]), int(f[5]), int(f[6]), bytes.fromhex(f[7]), run)
            run.dumps.append(d)
            pending.append(d)
        elif tag == "C" and len(f) >= 5:
            ok = f[4] == "ok"
            run.counters.append((int(f[1]), int(f[3]), ok))
            if ok:
                for d in pending:
                    d.counter = int(f[3])
                    d.frame = d.counter - 1
            pending = []
        elif tag == "D" and len(f) >= 4:
            run.reports.append((int(f[1]), int(f[2]), bytes.fromhex(f[3])))
        elif tag in ("R", "F") and len(f) >= 2:
            run.edges.append((tag, int(f[1])))
        else:
            run.events.append(f)
    return runs


def parse(path):
    with open_text(path) as f:
        return parse_lines(f)


class Reference:
    def __init__(self, values, source):
        self.values = values
        self.source = source

    @classmethod
    def from_runs(cls, runs, min_frame=5, touch_limit=24):
        frame4 = [d for r in runs for d in r.dumps if d.mode == 1 and d.aligned and d.frame == 4]
        if frame4:
            dec = decode(frame4[0])
            return cls([[float(v) if v is not None else None for v in row] for row in dec["hist1"]], "frame 4 dump")
        cands = [decode(d)["hist1"] for r in runs for d in r.dumps
                 if d.mode == 1 and d.aligned and d.frame is not None and d.frame >= min_frame]
        if not cands:
            return None
        med = [[statistics.median([h[i][j] for h in cands if h[i][j] is not None] or [0]) for j in range(COLS)]
               for i in range(ROWS)]
        idle = [h for h in cands if all(h[i][j] is None or abs(h[i][j] - med[i][j]) < touch_limit
                                        for i in range(ROWS) for j in range(COLS))]
        if not idle:
            return None
        vals = [[statistics.fmean([h[i][j] for h in idle if h[i][j] is not None] or [med[i][j]]) for j in range(COLS)]
                for i in range(ROWS)]
        return cls(vals, f"mean of {len(idle)} idle mode-1 dumps (frames >= {min_frame}, {len(cands) - len(idle)} "
                         f"with a node {touch_limit} or more off the median left out); one conversion of noise per node")


def difference(ref, dec):
    return [[None if ref.values[i][j] is None or dec["hist1"][i][j] is None else ref.values[i][j] - dec["hist1"][i][j]
             for j in range(COLS)] for i in range(ROWS)]


class ReplayScenario:
    def __init__(self, runs, ref, t_origin=None):
        self.sid = "S17"
        self.frames = []
        for r in runs:
            for d in r.dumps:
                if d.mode == 1 and d.aligned:
                    self.frames.append((d.read_end, difference(ref, decode(d))))
        self.frames.sort(key=lambda x: x[0])
        self.t0 = t_origin if t_origin is not None else (self.frames[0][0] if self.frames else 0)
        self.times = [t - self.t0 for t, _ in self.frames]

    def frame_at(self, t_ns):
        k = bisect.bisect_right(self.times, t_ns) - 1
        return self.frames[k][1] if k >= 0 else None

    def fingers_at(self, t_ns, frame_seq):
        d = self.frame_at(t_ns)
        if d is None:
            return [], None
        return [], {(i, j): v for i, row in enumerate(d) for j, v in enumerate(row) if v}


def summary(runs):
    out = []
    for r in runs:
        modes = {}
        for d in r.dumps:
            modes[d.mode] = modes.get(d.mode, 0) + 1
        dec = [decode(d) for d in r.dumps]
        thr = [x["detect_thr"] for x in dec if x and "detect_thr" in x]
        out.append({
            "schedule": r.schedule,
            "dumps": modes,
            "misaligned": sum(1 for d in r.dumps if not d.aligned),
            "shift1": sum(1 for d in r.dumps if d.shifted),
            "frame4": any(d.frame == 4 for d in r.dumps if d.mode == 1),
            "reports": len(r.reports),
            "counters": len(r.counters),
            "detect_thr": {str(v): thr.count(v) for v in sorted(set(thr))},
            "end": r.end[4:] if r.end else None,
        })
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(prog="replay.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("summary")
    s.add_argument("file")
    d = sub.add_parser("decode")
    d.add_argument("file")
    f = sub.add_parser("selftest")
    f.add_argument("--fault", action="store_true")
    args = ap.parse_args(argv)
    if args.cmd == "summary":
        print(json.dumps(summary(parse(args.file)), indent=1))
        return 0
    if args.cmd == "decode":
        for r in parse(args.file):
            for dmp in r.dumps:
                rec = decode(dmp)
                print(json.dumps({"t_ns": dmp.read_end, "frame": dmp.frame, "shifted": dmp.shifted,
                                  "aligned": dmp.aligned, "decoded": rec}))
        return 0
    import unittest
    here = os.path.dirname(os.path.abspath(__file__))
    if args.fault:
        sys.path.insert(0, here)
        import replay as target
        target.s16 = lambda lo, hi: None if lo is None or hi is None else lo | (hi << 8)
    suite = unittest.defaultTestLoader.discover(os.path.join(here, "tests"), pattern="test_replay.py",
                                                top_level_dir=os.path.join(here, "tests"))
    return 0 if unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())

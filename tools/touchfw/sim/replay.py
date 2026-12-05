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
                 "aligned", "counter", "frame", "run", "problem")

    def __init__(self, mode, req_start, req_end, read_end, fall, length, raw, run):
        self.mode, self.req_start, self.req_end, self.read_end = mode, req_start, req_end, read_end
        self.fall, self.length, self.raw, self.run = fall, length, raw, run
        self.counter = self.frame = None
        self.problem = check_payload(mode, length, raw)
        if self.problem:
            self.aligned, self.shifted, self.data = False, False, None
        else:
            self.aligned, self.shifted, self.data = align(mode, raw)
            if not self.aligned:
                self.problem = "matches neither frame"


class Run:
    def __init__(self, start_line):
        self.start = start_line
        self.end = None
        self.dumps = []
        self.reports = []
        self.counters = []
        self.edges = []
        self.events = []
        self.reset_t = None
        self.pending = []

    @property
    def schedule(self):
        f = self.start
        return f[5] if len(f) > 5 and f[4] == "record" else None

    @property
    def tool_frame4(self):
        if not self.end:
            return None
        for item in self.end:
            if item.startswith("frame4="):
                return item.split("=", 1)[1] == "yes"
        return None


def check_payload(mode, length, raw):
    if mode not in DUMP_LEN:
        return f"unknown mode {mode}"
    if length != len(raw):
        return f"length field {length}, payload {len(raw)} bytes"
    if len(raw) != DUMP_LEN[mode]:
        return f"payload {len(raw)} bytes, mode {mode} needs {DUMP_LEN[mode]}"
    if len(set(raw)) == 1:
        return f"all bytes {raw[0]:#04x}"
    return None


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
    for n, line in enumerate(lines, 1):
        try:
            _parse_line(line, runs)
        except (ValueError, IndexError) as e:
            raise ValueError(f"line {n}: {e}") from None
    return runs


def _parse_line(line, runs):
    f = line.split()
    if not f:
        return
    tag = f[0]
    if tag == "T" and len(f) > 3 and f[3] == "start":
        runs.append(Run(f))
        return
    if not runs:
        runs.append(Run(["T", "0", "0", "start", "unknown"]))
    run = runs[-1]
    if tag == "T" and len(f) > 3 and f[3] == "end":
        run.end = f
    elif tag == "P" and len(f) >= 8:
        d = Dump(int(f[1]), int(f[2]), int(f[3]), int(f[4]), int(f[5]), int(f[6]), bytes.fromhex(f[7]), run)
        run.dumps.append(d)
        run.pending.append(d)
    elif tag == "C" and len(f) >= 5:
        ok = f[4] == "ok"
        run.counters.append((int(f[1]), int(f[3]), ok))
        if ok and run.pending:
            d = run.pending[-1]
            d.counter = int(f[3])
            d.frame = d.counter - 1
        run.pending.clear()
    elif tag == "D" and len(f) >= 4:
        run.reports.append((int(f[1]), int(f[2]), bytes.fromhex(f[3])))
    elif tag in ("R", "F") and len(f) >= 2:
        run.edges.append((tag, int(f[1])))
    elif tag == "Z" and len(f) >= 2:
        if run.reset_t is None:
            run.reset_t = int(f[1])
        run.events.append(f)
    else:
        run.events.append(f)


def parse(path):
    with open_text(path) as f:
        return parse_lines(f)


class ReferenceRefused(ValueError):
    pass


class Reference:
    def __init__(self, values, source):
        self.values = values
        self.source = source

    @classmethod
    def from_run(cls, run, min_frame=5, touch_limit=24, quantile=0.8, min_quiet=3):
        frame4 = [d for d in run.dumps if d.mode == 1 and d.aligned and d.frame == 4]
        if frame4:
            dec = decode(frame4[0])
            return cls([[float(v) if v is not None else None for v in row] for row in dec["hist1"]], "frame 4 dump")
        cands = [h for h in (decode(d)["hist1"] for d in run.dumps
                             if d.mode == 1 and d.aligned and d.frame is not None and d.frame >= min_frame)
                 if plausible(h)]
        if not cands:
            return None
        top = []
        for i in range(ROWS):
            row = []
            for j in range(COLS):
                vals = sorted(h[i][j] for h in cands if h[i][j] is not None)
                row.append(vals[min(len(vals) - 1, int(quantile * (len(vals) - 1) + 0.5))] if vals else None)
            top.append(row)
        quiet = [h for h in cands if all(h[i][j] is None or top[i][j] is None or h[i][j] > top[i][j] - touch_limit
                                         for i in range(ROWS) for j in range(COLS))]
        if len(quiet) < min_quiet:
            return None
        vals = [[statistics.fmean([h[i][j] for h in quiet if h[i][j] is not None] or [top[i][j]])
                 if top[i][j] is not None else None for j in range(COLS)] for i in range(ROWS)]
        above = sum(1 for h in cands if any(h[i][j] is not None and vals[i][j] is not None and
                                            h[i][j] >= vals[i][j] + touch_limit for i in range(ROWS) for j in range(COLS)))
        if above:
            raise ReferenceRefused(f"{above} of {len(cands)} dumps have a node {touch_limit} or more above the chosen level: "
                                   f"a finger covered a node in more than {int(quantile * 100)} % of the dumps; use the "
                                   f"frame-4 dump or an idle run")
        return cls(vals, f"quiet-dump rule: per node the {int(quantile * 100)}th percentile of {len(cands)} mode-1 dumps "
                         f"(frames >= {min_frame}) as the untouched level (a finger only lowers raw), then the mean of the "
                         f"{len(quiet)} dumps with no node {touch_limit} or more below it; valid while a finger covers a "
                         f"node in less than {int(quantile * 100)} % of the dumps; one conversion of noise per node")


def plausible(hist, lo=100, hi=250):
    vals = sorted(v for row in hist for v in row if v is not None)
    return bool(vals) and lo <= vals[len(vals) // 2] <= hi


def difference(ref, dec):
    return [[None if ref.values[i][j] is None or dec["hist1"][i][j] is None else ref.values[i][j] - dec["hist1"][i][j]
             for j in range(COLS)] for i in range(ROWS)]


class ReplayScenario:
    def __init__(self, run, ref=None):
        if isinstance(run, (list, tuple)):
            if len(run) != 1:
                raise ValueError("a replay uses one run: each run has its own reset, calibration and reference")
            run = run[0]
        self.sid = "S17"
        self.run = run
        self.ref = ref or Reference.from_run(run)
        if self.ref is None:
            raise ValueError("no reference for this run (no frame-4 dump and fewer than 3 quiet dumps)")
        origin = run.reset_t if run.reset_t is not None else min((d.req_start for d in run.dumps), default=0)
        self.frames = sorted((d.req_start - origin, difference(self.ref, decode(d)))
                             for d in run.dumps if d.mode == 1 and d.aligned)
        self.times = [t for t, _ in self.frames]

    def frame_at(self, t_ns):
        k = bisect.bisect_right(self.times, t_ns) - 1
        return self.frames[k][1] if k >= 0 else None

    def fingers_at(self, t_ns, frame_seq):
        d = self.frame_at(t_ns)
        if d is None:
            return [], None
        return [], {(i, j): v for i, row in enumerate(d) for j, v in enumerate(row) if v}

    def noise_at(self, t_ns):
        return {"sigma_w": 0.0, "sigma_row": 0.0, "sigma_fc": 0.0, "m_listen": 0.0, "m_scan": 0.0, "m_ambient": 0.0}


def summary(runs):
    out = []
    for r in runs:
        modes = {}
        for d in r.dumps:
            modes[d.mode] = modes.get(d.mode, 0) + 1
        dec = [decode(d) for d in r.dumps]
        thr = [x["detect_thr"] for x in dec if x and "detect_thr" in x]
        frame4 = any(d.frame == 4 for d in r.dumps if d.mode == 1)
        warnings = []
        if r.tool_frame4 is not None and r.tool_frame4 != frame4:
            warnings.append(f"frame-4 rule (counter - 1) says {frame4}, the tool's end line says {r.tool_frame4} (G-SIM-21)")
        shifted = sum(1 for d in r.dumps if d.shifted)
        if shifted:
            warnings.append(f"node (0, 0) unknown in {shifted} shifted dumps: no stimulus there in a replay, and a mode-4 "
                            "snapshot gives no code for it (the calibration override keeps the simulated code)")
        out.append({
            "schedule": r.schedule,
            "dumps": modes,
            "misaligned": sum(1 for d in r.dumps if not d.aligned),
            "problems": sorted({d.problem for d in r.dumps if d.problem}),
            "shift1": shifted,
            "frame4": frame4,
            "warnings": warnings,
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

#!/usr/bin/env python3
import argparse
import json
import os
import struct
import sys

PROVENANCE = ("Deep profile: reads vendor RAM through the simulator. Addresses and record layouts are those of "
              "docs/touch-firmware-algorithms.md (sections 0, 10-12) and tools/touchfw/re/symbols.tsv, written from the "
              "disassembly of the vendor image. Output describes vendor internals and is not for clean-room implementers.")
PUBLISH = 0x0568
DETECT = 0xB022
RAW_DIFF = 0x20000668
FRAME_COUNTER = 0x2000000C
CAND_COUNT = 0x20000A1F
CANDIDATES = 0x2000091A
CAND_PEAKS = 0x2000090E
SLOTS = 0x2000093E
SLOT_SIZE = 36
TOUCH_COUNT = 0x20000A23
QUIET = 0x20000A1D
DETECT_THR = 0x20000A1A
NOISE_MASK = 0x20000ADC
PALM = 0x20000002
PERIOD = 0x20000A1E
CFG_HOLD = 0x1604 + 0x2D
CFG_SLOTS = 0x1604 + 0x0B
CFG_PERIOD_IDLE = 0x1604 + 0x6A
NEAR_X = 2 * 60.0
NEAR_Y = 2 * 480.0 / 13


def slot(raw):
    sid, flags, state, age, pcol, prow, at_down, hold = raw[:8]
    ox, oy = struct.unpack_from("<hh", raw, 0x0E)
    rx, ry = struct.unpack_from("<hh", raw, 0x18)
    return {"id": sid, "flags": flags, "state": state, "age": age, "peak": [pcol, prow], "at_down": at_down,
            "hold": hold, "x": ox, "y": oy, "raw": [rx, ry]}


class FrameTap:
    def __init__(self, system):
        self.system = system
        self.records = []
        flash = system.flash
        self.n_slots = flash[CFG_SLOTS]
        self.hold = flash[CFG_HOLD]
        self.idle_period = flash[CFG_PERIOD_IDLE]
        self.dmax = {}
        system.chip.add_call_watch(PUBLISH, self)
        system.chip.add_call_watch(DETECT, DetectTap(self))

    def on_entry(self, chip):
        rd = chip.read_ram
        n = rd(CAND_COUNT, 1)[0]
        cands = [struct.unpack_from("<HHH", rd(CANDIDATES + 6 * i, 6)) for i in range(min(n, 6))]
        slots = [slot(rd(SLOTS + SLOT_SIZE * i, SLOT_SIZE)) for i in range(self.n_slots)]
        self.records.append({
            "t_ns": chip.t // 1000,
            "frame_seq": self.system.timer.reload_count,
            "frame_counter": struct.unpack("<I", rd(FRAME_COUNTER, 4))[0],
            "cand": [list(c) for c in cands],
            "touch_count": rd(TOUCH_COUNT, 1)[0],
            "quiet": rd(QUIET, 1)[0],
            "detect_thr": rd(DETECT_THR, 1)[0],
            "noise_mask": struct.unpack("<I", rd(NOISE_MASK, 4))[0],
            "palm": rd(PALM, 1)[0],
            "period": rd(PERIOD, 1)[0],
            "slots": [s for s in slots if s["id"] < self.n_slots],
            "dmax": self.dmax.get(self.system.timer.reload_count),
        })
        return None

    def write(self, path):
        with open(path, "w") as f:
            f.write(json.dumps({"profile": "deep", "provenance": PROVENANCE, "hold": self.hold}) + "\n")
            for r in self.records:
                f.write(json.dumps(r) + "\n")


class DetectTap:
    def __init__(self, frames):
        self.frames = frames

    def on_entry(self, chip):
        d = struct.unpack("<104h", chip.read_ram(RAW_DIFF, 208))
        self.frames.dmax[self.frames.system.timer.reload_count] = max(d)
        return None


def near(a, b):
    return abs(a[0] - b[0]) <= NEAR_X and abs(a[1] - b[1]) <= NEAR_Y


def attribute(records, contacts, hold, idle_period):
    runs = {}
    per_frame = []
    for c in contacts:
        run, kinds = 0, []
        for r in records:
            t = r["t_ns"]
            if not c.active(t, 0, 0) or t < c.t_on + 50_000_000:
                if run:
                    runs.setdefault(run, []).append(max(set(kinds), key=kinds.count))
                run, kinds = 0, []
                continue
            pos = c.pos(t)
            has_cand = any(near((x, y), pos) for x, y, _ in r["cand"])
            matched = any(s["hold"] == hold - 1 and near((s["raw"][0], s["raw"][1]), pos) for s in r["slots"])
            if matched:
                if run:
                    runs.setdefault(run, []).append(max(set(kinds), key=kinds.count))
                run, kinds = 0, []
                continue
            if r["palm"]:
                kind = "palm"
            elif r["period"] == idle_period and not r["cand"]:
                kind = "large object"
            elif has_cand:
                kind = "candidate unmatched"
            else:
                kind = "no candidate"
            per_frame.append({"fid": c.fid, "frame_seq": r["frame_seq"], "kind": kind})
            run += 1
            kinds.append(kind)
        if run:
            runs.setdefault(run, []).append(max(set(kinds), key=kinds.count))
    hist = {}
    for k, kinds in sorted(runs.items()):
        cnt = {}
        for kind in kinds:
            cnt[kind] = cnt.get(kind, 0) + 1
        hist[str(k)] = cnt
    return {"miss_runs": hist, "miss_frames": len(per_frame)}


def anatomy(records):
    thr = {}
    for r in records:
        thr[r["detect_thr"]] = thr.get(r["detect_thr"], 0) + 1
    return {
        "frames": len(records),
        "detect_thr": {str(k): v for k, v in sorted(thr.items())},
        "noise_mask_frames": sum(1 for r in records if r["noise_mask"]),
        "palm_frames": sum(1 for r in records if r["palm"]),
        "candidate_counts": {str(n): sum(1 for r in records if len(r["cand"]) == n) for n in range(7)},
    }


def load(path):
    with open(path) as f:
        head = json.loads(f.readline())
        return head, [json.loads(line) for line in f]


def main(argv=None):
    ap = argparse.ArgumentParser(prog="simdeep.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("summary")
    s.add_argument("frames")
    s.add_argument("--scenario", default=None)
    s.add_argument("--idle-period", type=int, default=12)
    args = ap.parse_args(argv)
    head, recs = load(args.frames)
    out = {"profile": "deep", "anatomy": anatomy(recs)}
    if args.scenario:
        here = os.path.dirname(os.path.abspath(__file__))
        sys.path.insert(0, os.path.join(here, "..", "..", "sim"))
        import scenarios
        from simmetrics import TrueContact
        sc = scenarios.build(args.scenario)
        out.update(attribute(recs, [TrueContact(t) for t in sc.tracks], head["hold"], args.idle_period))
    print(json.dumps(out, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())

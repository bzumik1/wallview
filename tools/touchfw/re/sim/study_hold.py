#!/usr/bin/env python3
import argparse
import bisect
import glob
import hashlib
import json
import os
import random
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
SIM = os.path.join(REPO, "tools", "touchfw", "sim")
sys.path.insert(0, SIM)
sys.path.insert(0, HERE)

PROVENANCE = ("S against S6 and S7 study (signal plan section 5): the image variants, the expected visibility rule "
              "and the release timing come from the vendor tracker and publish code (docs/touch-firmware-algorithms.md "
              "12.4-12.5, 16), written from the disassembly. Vendor-internal output (deep profile).")
CFG_HOLD = 0x1604 + 0x2D
FAULT_AT = 0x05C0
FAULT_WAS = (0x06, 0x28)
PARAMS = os.path.join(SIM, "params-default.json")
OUT = os.path.join(REPO, "out", "touchfw-sim", "study-hold")
CLASS_SETS = {
    "S finger": ["snap-P-finger-002247", "snap-P-finger-003043", "snap-P-finger-204537", "snap-P-finger-205035"],
    "P": ["try-F-noneighbour-finger-"],
    "S stylus": ["snap-P-finger-203824", "snap-P-finger-204045", "snap-P-finger-204324", "snap-P-finger-204818"],
    "F": ["016b6-65496-u16-finger-"],
    "H": ["016b6-65496-u16_01605-32-finger-"],
    "A": ["016b2-0-u16-finger-"],
}


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def params_state():
    rel = os.path.relpath(PARAMS, REPO)
    digest = sha256_file(PARAMS)
    tracked = subprocess.run(["git", "-C", REPO, "ls-files", "--error-unmatch", rel], capture_output=True).returncode == 0
    clean = tracked and subprocess.run(["git", "-C", REPO, "diff", "--quiet", "HEAD", "--", rel]).returncode == 0
    return digest, clean


def check_params(expected, dev):
    digest, clean = params_state()
    if dev:
        return digest, "development run: not a study result"
    if not clean:
        raise SystemExit(f"{os.path.relpath(PARAMS, REPO)} is not committed unchanged; refusing (use --dev for a development run)")
    if expected and expected != digest:
        raise SystemExit(f"params sha256 {digest} differs from the configured {expected}; refusing")
    if not expected:
        raise SystemExit("give --params-sha with the hash of the frozen parameter file, or --dev")
    return digest, "study run"


def images():
    from system import load_image
    flash, _ = load_image("S")
    if flash[CFG_HOLD] != 5:
        raise SystemExit(f"image S: cfg[0x2d] = {flash[CFG_HOLD]}, expected 5")
    if tuple(flash[FAULT_AT:FAULT_AT + 2]) != FAULT_WAS:
        raise SystemExit("image S: the release compare is not where the plan says; no fault image")
    out = {"S": bytes(flash)}
    for name, hold in (("S6", 6), ("S7", 7)):
        b = bytearray(flash)
        b[CFG_HOLD] = hold
        out[name] = bytes(b)
    b = bytearray(out["S7"])
    b[FAULT_AT] = 0x07
    out["S7-fault"] = bytes(b)
    out["vendor"] = load_image("vendor")[0]
    return out


def new_system(flash, panel):
    from system import System, load_rom, load_vendor_params
    from host import mainline_driver
    system = System(flash, load_rom(), load_vendor_params()["wiring"], panel=panel)
    system.host.start("driver", mainline_driver)
    return system


def run_until_frame(system, frame, cap_ms):
    t = 0
    while system.timer.reload_count < frame and t < cap_ms:
        system.run_ms(t + 500)
        t += 500
    return system.timer.reload_count


def reports_by_frame(system, tap):
    pubs = [(r["t_ns"], r["frame_seq"]) for r in tap.records]
    times = [t for t, _ in pubs]
    out = {}
    for line in system.host.lines:
        if line[0] != "D" or len(line) < 8:
            continue
        t = int(line[1])
        k = bisect.bisect_right(times, t) - 1
        if k < 0:
            continue
        points, status = int(line[3]), int(line[4])
        kind = "count0" if points == 0 else ("pressed" if status == 3 else "event0")
        out.setdefault(pubs[k][1], []).append(kind)
    return out


def condition_holds(variant, g, rec, idle_period):
    frames = [rec.get(f) for f in g.frames()]
    if any(r is None for r in frames):
        return False
    mid = g.first + g.k // 2
    if variant == "0":
        return all(not r["cand"] for r in frames)
    if variant == "a":
        return all(not r["cand"] and (r["dmax"] or 0) > 60 for r in frames)
    if variant == "b":
        return all(bool(r["cand"]) == (r["frame_seq"] == mid) for r in frames)
    if variant == "c":
        return all(r["cand"] for r in frames)
    if variant == "d":
        return rec[mid]["period"] == idle_period and not rec[mid]["cand"]
    return False


def predicted_visible(variant, k, hold):
    limit = hold - 1
    if variant == "0":
        return k >= limit
    if variant == "b":
        first = k // 2
        return max(first, k - first - 1) >= limit
    return None


def run_gaps(name, flash, variant, reps, seed, params):
    import scenarios
    import stimulus
    from simdeep import FrameTap
    sc = scenarios.s13(params, variant, reps)
    panel = stimulus.PanelModel(sc, None, params, seed)
    system = new_system(flash, panel)
    tap = FrameTap(system)
    last = max(g.first + g.k for g in sc.gap_list) + 40
    reached = run_until_frame(system, last, sc.duration_ns // 1_000_000)
    by_frame = reports_by_frame(system, tap)
    rec = {r["frame_seq"]: r for r in tap.records}
    truth = {e["frame_seq"]: bool(e["fingers"]) for e in panel.truth_log}
    hold = flash[CFG_HOLD]
    rows = {}
    mism = []
    finger_missing = [g.first for g in sc.gap_list if not (truth.get(g.first - 1) and truth.get(g.first + g.k))]
    for g in sc.gap_list:
        window = range(g.first, g.first + g.k + 3)
        seen = [kind for f in window for kind in by_frame.get(f, [])]
        visible = "event0" in seen or "count0" in seen
        before = by_frame.get(g.first - 1, [])
        valid = "pressed" in before and condition_holds(variant, g, rec, tap.idle_period)
        pred = predicted_visible(variant, g.k, hold)
        row = rows.setdefault(g.k, {"gaps": 0, "valid": 0, "visible": 0, "predicted": pred})
        row["gaps"] += 1
        if not valid:
            continue
        row["valid"] += 1
        row["visible"] += visible
        if pred is not None and visible != pred:
            mism.append({"k": g.k, "first": g.first, "seen": seen})
    return {"image": name, "variant": variant, "hold": hold, "frames_reached": reached, "frames_needed": last,
            "finger_missing_around_gap": finger_missing[:20], "n_finger_missing": len(finger_missing),
            "by_k": {str(k): v for k, v in sorted(rows.items())}, "mismatches": mism[:20],
            "n_mismatch": len(mism) + len(finger_missing)}


def lift_scenario(params):
    import scenarios as scn
    sc = scn.Scenario("H3", "lifts for the release timing", "count-0 release after a lift")
    t = scn.SETTLE_NS
    for i in range(3):
        sc.add(scn.Track(i + 1, t, scn.Path(*scn.T1).hold(1_000_000_000), 140))
        t += 1_000_000_000 + 3_000_000_000
    sc.duration_ns = t
    return sc


def run_h3(name, flash, seed, params):
    import stimulus
    from simdeep import FrameTap
    sc = lift_scenario(params)
    panel = stimulus.PanelModel(sc, None, params, seed)
    system = new_system(flash, panel)
    tap = FrameTap(system)
    system.run_ms(sc.duration_ns // 1_000_000)
    by_frame = reports_by_frame(system, tap)
    frames = sorted(by_frame)
    last_frame = system.timer.reload_count
    lifts = []
    for f in frames:
        if "event0" not in by_frame[f]:
            continue
        later = [g for g in frames if g > f]
        nxt_pressed = next((g for g in later if "pressed" in by_frame[g]), None)
        c0 = next((g for g in later if "count0" in by_frame[g] and (nxt_pressed is None or g < nxt_pressed)), None)
        quiet_after = (nxt_pressed - f) if nxt_pressed is not None else None
        lifts.append({"event0_frame": f, "count0_after_frames": None if c0 is None else c0 - f,
                      "next_pressed_after_frames": quiet_after,
                      "observed_frames_after": (nxt_pressed if nxt_pressed is not None else last_frame) - f})
    hold = flash[CFG_HOLD]
    expect = 2 if hold <= 6 else 200
    return {"image": name, "hold": hold, "lifts": lifts, "expected_count0_after": expect,
            "ok": bool(lifts) and all(l["count0_after_frames"] is not None and abs(l["count0_after_frames"] - expect) <= 1
                                      for l in lifts if l["observed_frames_after"] > 210)}


def capture_classes(dest):
    import simmetrics as sm
    files = sorted(glob.glob(os.path.join(dest, "captures", "**", "*finger*.txt.gz"), recursive=True))
    if not files:
        sm.extract_pr24(REPO, sm.PR24_BRANCH, dest)
        files = sorted(glob.glob(os.path.join(dest, "captures", "**", "*finger*.txt.gz"), recursive=True))
    result = {}
    rng = random.Random(1)
    pooled = []
    for label, pats in CLASS_SETS.items():
        runs = []
        for p in files:
            if not any(("sweep-" + q) in os.path.basename(p) for q in pats):
                continue
            reads, _ = sm.load_capture(p)
            _, drops, _ = sm.split_contacts(reads)
            classes = []
            for _, a, b in drops:
                gap = reads[a + 1:b]
                if any(g.points == 0 for g in gap):
                    classes.append("visible")
                    continue
                prev = [i for i in range(a + 1) if reads[i].pressed]
                unit = reads[a + 1].t - reads[prev[-1]].t if prev else 0
                k = 2 + (reads[b].t - reads[a + 1].t) / unit if unit else 99
                classes.append("ambiguous" if k >= 6.0 else "hidden")
            runs.append(classes)
        n = sum(len(r) for r in runs)
        h = sum(r.count("hidden") for r in runs)
        amb = sum(r.count("ambiguous") for r in runs)
        lo, hi = bootstrap(runs, rng)
        result[label] = {"runs": len(runs), "dropouts": n, "visible": n - h - amb, "hidden": h, "ambiguous": amb,
                         "share": [round(h / n, 3), round((h + amb) / n, 3)] if n else None,
                         "cluster_bootstrap": [lo, hi]}
        if label in ("S finger", "P"):
            pooled += runs
    n = sum(len(r) for r in pooled)
    h = sum(r.count("hidden") for r in pooled)
    amb = sum(r.count("ambiguous") for r in pooled)
    lo, hi = bootstrap(pooled, rng)
    result["P + S finger"] = {"dropouts": n, "hidden": h, "ambiguous": amb,
                              "share": [round(h / n, 3), round((h + amb) / n, 3)], "cluster_bootstrap": [lo, hi]}
    return result


def bootstrap(runs, rng, b=20000):
    vals = []
    for _ in range(b):
        s = [rng.choice(runs) for _ in runs]
        n = sum(len(x) for x in s)
        if n:
            vals.append((sum(x.count("hidden") for x in s) / n,
                         sum(x.count("hidden") + x.count("ambiguous") for x in s) / n))
    if not vals:
        return None, None
    lo = sorted(v[0] for v in vals)
    hi = sorted(v[1] for v in vals)
    return round(lo[int(0.025 * len(lo))], 3), round(hi[int(0.975 * len(hi))], 3)


def selftest(fault=False):
    import unittest
    pv = (lambda v, k, h: predicted_visible(v, k + 1, h)) if fault else predicted_visible

    class Rules(unittest.TestCase):
        def test_visibility_rule(self):
            self.assertEqual([k for k in range(1, 13) if pv("0", k, 5)], list(range(4, 13)))
            self.assertEqual([k for k in range(1, 13) if pv("0", k, 7)], list(range(6, 13)))
            self.assertEqual([k for k in range(3, 13) if pv("b", k, 5)], list(range(8, 13)))
            self.assertIsNone(pv("c", 5, 5))

        def test_conditions(self):
            class G:
                first, k = 10, 3

                def frames(self):
                    return range(10, 13)
            base = {"cand": [], "dmax": 0, "period": 9}
            rec = {f: dict(base, frame_seq=f) for f in range(10, 13)}
            self.assertTrue(condition_holds("0", G(), rec, 12))
            self.assertFalse(condition_holds("a", G(), rec, 12))
            rec[11]["cand"] = [[1, 2, 3]]
            self.assertTrue(condition_holds("b", G(), rec, 12))
            self.assertFalse(condition_holds("0", G(), rec, 12))

        def test_bootstrap_brackets(self):
            runs = [["hidden", "visible"], ["ambiguous", "visible", "hidden"]]
            lo, hi = bootstrap(runs, random.Random(1), 2000)
            self.assertLessEqual(lo, hi)
            self.assertGreaterEqual(lo, 0.0)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(Rules)
    return unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful()


def write_report(name, report):
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, name + ".json")
    with open(path, "w") as f:
        json.dump(report, f, indent=1)
    return path


def main(argv=None):
    ap = argparse.ArgumentParser(prog="study_hold.py")
    ap.add_argument("--params-sha", default=None)
    ap.add_argument("--dev", action="store_true")
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("captures")
    c.add_argument("--out", default=os.path.join(REPO, "out", "touchfw-sim", "pr24"))
    g = sub.add_parser("gaps")
    g.add_argument("--images", default="S,S6,S7")
    g.add_argument("--variants", default="0,a,b,c,d")
    g.add_argument("--reps", type=int, default=20)
    g.add_argument("--seed", type=int, default=1)
    h = sub.add_parser("h3")
    h.add_argument("--images", default="S,S7,S7-fault")
    h.add_argument("--seed", type=int, default=1)
    t = sub.add_parser("selftest")
    t.add_argument("--fault", action="store_true")
    args = ap.parse_args(argv)
    if args.cmd == "selftest":
        return 0 if selftest(args.fault) else 1
    if args.cmd == "captures":
        res = capture_classes(args.out)
        print(json.dumps(res, indent=1))
        write_report("captures", {"provenance": PROVENANCE, "classes": res})
        return 0
    import stimulus
    digest, status = check_params(args.params_sha, args.dev)
    params = stimulus.load_params()
    imgs = images()
    meta = {"provenance": PROVENANCE, "params_sha256": digest, "status": status,
            "images": {k: hashlib.sha256(v).hexdigest() for k, v in imgs.items()}}
    if args.cmd == "gaps":
        results = []
        bad = 0
        for name in args.images.split(","):
            for v in args.variants.split(","):
                r = run_gaps(name, imgs[name], v, args.reps, args.seed, params)
                bad += r["n_mismatch"]
                print(json.dumps({k: r[k] for k in ("image", "variant", "hold", "n_mismatch", "n_finger_missing",
                                                    "frames_reached", "frames_needed")}))
                for k, row in r["by_k"].items():
                    print(f"   k={k:>2} gaps {row['gaps']} valid {row['valid']} visible {row['visible']} predicted {row['predicted']}")
                results.append(r)
        print(write_report(f"gaps-{args.reps}", {**meta, "results": results}))
        return 1 if bad else 0
    if args.cmd == "h3":
        results = [run_h3(name, imgs[name], args.seed, params) for name in args.images.split(",")]
        for r in results:
            print(json.dumps(r))
        print(write_report("h3", {**meta, "results": results}))
        fault = [r for r in results if r["image"] == "S7-fault"]
        normal = [r for r in results if r["image"] != "S7-fault"]
        ok = all(r["ok"] for r in normal) and all(not r["ok"] for r in fault)
        return 0 if ok else 1
    return 2


if __name__ == "__main__":
    sys.exit(main())

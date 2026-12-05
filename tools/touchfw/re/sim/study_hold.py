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
    for name, imm in (("S7-fault", 0x07), ("S7-fault5", 0x05)):
        b = bytearray(out["S7"])
        b[FAULT_AT] = imm
        out[name] = bytes(b)
    out["vendor"] = load_image("vendor")[0]
    return out


def counter_driver(runner, prog):
    from host import MS, US, read_reg, report_line, _write_retry
    yield ("reset", 20 * MS)
    yield ("sleep", 60 * MS)
    yield from _write_retry(runner, [0xD1, 0x09], 2)
    while True:
        res = yield ("edge", "fall", None, True)
        if res != "edge":
            continue
        yield ("sleep", max(0, 200 * US - runner.latency_ps))
        tr = yield read_reg(0xD000, 28)
        report_line(tr, runner)
        yield from _write_retry(runner, [0xD0, 0x00, 0xAB], 2)
        tr = yield read_reg(0xD040, 6)
        if tr["ok"]:
            b = tr["reads"][0]
            count = (b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]
            ok = ((b[0] + b[1] + b[2] + b[3] + 0xA5) & 0xFFFF) == ((b[4] << 8) | b[5])
            runner.log("C", tr["t0"] // 1000, count, int(ok))
        else:
            runner.log("CE", tr["t0"] // 1000)


def new_system(flash, panel, host="driver"):
    from system import System, load_rom, load_vendor_params
    from host import mainline_driver
    system = System(flash, load_rom(), load_vendor_params()["wiring"], panel=panel)
    system.host.start("driver", counter_driver if host == "counter" else mainline_driver)
    return system


def run_until_frame(system, frame, cap_ms):
    t = 0
    while system.timer.reload_count < frame and t < cap_ms:
        system.run_ms(t + 500)
        t += 500
    return system.timer.reload_count


def read_points(line):
    raw = bytes.fromhex(line[8]) if len(line) > 8 else b""
    n = raw[5] & 0x7F if len(raw) > 5 else int(line[3])
    pts = []
    for i in range(min(n, 4)):
        o = 0 if i == 0 else 7 + 5 * (i - 1)
        if len(raw) >= o + 1:
            pts.append((raw[o] >> 4, (raw[o] & 0x0F) >> 1))
    return n, pts


def reports_by_frame(system, tap):
    pubs = [(r["t_ns"], r["frame_seq"]) for r in tap.records]
    times = [t for t, _ in pubs]
    out = {}
    for line in system.host.lines:
        if line[0] != "D" or len(line) < 8:
            continue
        k = bisect.bisect_right(times, int(line[1])) - 1
        if k < 0:
            continue
        n, pts = read_points(line)
        out.setdefault(pubs[k][1], []).append({"count": n, "points": pts})
    return out


def kinds(reads):
    out = []
    for r in reads:
        if r["count"] == 0:
            out.append("count0")
        elif any(st == 3 for _, st in r["points"]):
            out.append("pressed")
        else:
            out.append("event0")
    return out


def condition_holds(variant, g, rec, idle_period):
    frames = [rec.get(f) for f in g.frames()]
    after = rec.get(g.first + g.k)
    if any(r is None for r in frames) or after is None or not after["cand"]:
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
        return bool(rec[mid]["palm"])
    return False


def predict(variant, g, rec, hold):
    k, limit = g.k, hold - 1
    if variant == "0":
        return {"visible": k >= limit, "count0": k >= 6 and hold <= 6}
    if variant == "a":
        return {"visible": k >= limit, "count0": False}
    if variant == "b":
        first = k // 2
        return {"visible": max(first, k - first - 1) >= limit, "count0": first >= 6 and hold <= 6}
    if variant == "c":
        before = rec.get(g.first - 1)
        at_first = rec.get(g.first)
        if not before or not at_first or len(before["slots"]) != 1:
            return {"visible": None, "count0": None}
        if before["slots"][0]["at_down"] == 1:
            misses = k
        elif len(at_first["cand"]) >= 2:
            misses = k - 1
        else:
            misses = 0
        return {"visible": misses >= limit, "count0": False, "old_misses": misses}
    if variant == "d":
        before = k // 2
        alive_at_palm = before <= hold - 2
        return {"visible": True, "count0": alive_at_palm or (before >= 6 and hold <= 6)}
    return {"visible": None, "count0": None}


def predicted_visible(variant, k, hold):
    class G:
        pass
    g = G()
    g.k, g.first = k, 0
    return predict(variant, g, {}, hold)["visible"]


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
    unpredicted = 0
    excluded = []
    finger_missing = [g.first for g in sc.gap_list if not (truth.get(g.first - 1) and truth.get(g.first + g.k))]
    for g in sc.gap_list:
        before = by_frame.get(g.first - 1, [])
        ids = {pid for r in before for pid, st in r["points"] if st == 3}
        valid = "pressed" in kinds(before) and len(ids) == 1 and condition_holds(variant, g, rec, tap.idle_period)
        row = rows.setdefault(g.k, {"gaps": 0, "valid": 0, "visible": 0, "count0": 0, "predicted_visible": 0,
                                    "predicted_count0": 0, "no_prediction": 0})
        row["gaps"] += 1
        if not valid:
            excluded.append(g.first)
            continue
        old = ids.pop()
        window = [r for f in range(g.first, g.first + g.k + 3) for r in by_frame.get(f, [])]
        count0 = any(r["count"] == 0 for r in window)
        visible = count0 or any(pid == old and st != 3 for r in window for pid, st in r["points"])
        pred = predict(variant, g, rec, hold)
        row["valid"] += 1
        row["visible"] += visible
        row["count0"] += count0
        if pred["visible"] is None:
            row["no_prediction"] += 1
            unpredicted += 1
            continue
        row["predicted_visible"] += pred["visible"]
        row["predicted_count0"] += bool(pred["count0"])
        if visible != pred["visible"] or (pred["count0"] is not None and count0 != pred["count0"]):
            mism.append({"k": g.k, "first": g.first, "visible": visible, "count0": count0, "predicted": pred,
                         "seen": [kinds(by_frame.get(f, [])) for f in range(g.first, g.first + g.k + 3)]})
    empty_k = [k for k, v in rows.items() if not v["valid"]]
    strict = variant in scenarios.GAP_RESTING
    return {"image": name, "variant": variant, "hold": hold, "frames_reached": reached, "frames_needed": last,
            "finger_missing_around_gap": finger_missing[:20], "n_finger_missing": len(finger_missing),
            "k_without_valid_gap": empty_k, "no_prediction": unpredicted, "excluded_gaps": excluded[:20],
            "n_excluded": len(excluded), "excluded_count_as_mismatch": strict,
            "by_k": {str(k): v for k, v in sorted(rows.items())}, "mismatches": mism[:20],
            "n_mismatch": len(mism) + len(finger_missing) + len(empty_k) + (len(excluded) if strict else 0)}


RELEASE_AFTER = {5: 2, 6: 1, 7: 200}


def run_w5b(name, flash, reps, seed, params):
    import scenarios
    import simmetrics as sm
    import stimulus
    from simdeep import FrameTap
    sc = scenarios.s13(params, "0", reps)
    panel = stimulus.PanelModel(sc, None, params, seed)
    system = new_system(flash, panel, host="counter")
    tap = FrameTap(system)
    last = max(g.first + g.k for g in sc.gap_list) + 40
    run_until_frame(system, last, sc.duration_ns // 1_000_000)
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, f"w5b-{name}.txt")
    with open(path, "w") as f:
        for line in system.host.lines:
            f.write(" ".join(str(x) for x in line) + "\n")
    reads, falls, counts = sm.load_host(path)
    steps, share = sm.frame_steps(reads, counts, falls)
    pubs = [(r["t_ns"], r["frame_seq"]) for r in tap.records]
    times = [t for t, _ in pubs]
    true_frame = [pubs[bisect.bisect_right(times, r.t) - 1][1] for r in reads]
    true_steps = [None] + [b - a for a, b in zip(true_frame, true_frame[1:])]
    resolved = [(s, t) for s, t in zip(steps, true_steps) if s is not None and t is not None]
    wrong = sum(1 for s, t in resolved if s != t)
    unresolved = sum(1 for s, t in zip(steps, true_steps) if s is None and t is not None)
    ev = sm.hold_events(reads, steps)
    hold = flash[CFG_HOLD]
    frame_of = {i: true_frame[i] for i in range(len(reads))}
    found = {}
    for kind in ("hidden_type", "visible_dropouts"):
        for i in ev[kind]:
            f = frame_of[i]
            g = next((g for g in sc.gap_list if g.first - 1 <= f <= g.first + g.k + 3), None)
            found.setdefault(kind, []).append(g.k if g else None)
    expect_hidden = sorted(g.k for g in sc.gap_list if hold == 7 and g.k in (4, 5))
    expect_visible = sorted(g.k for g in sc.gap_list if g.k >= hold - 1)
    got_hidden = sorted(k for k in found.get("hidden_type", []) if k is not None)
    got_visible = sorted(k for k in found.get("visible_dropouts", []) if k is not None)
    long_ok = all(s <= (5 if hold == 7 else 3) for _, s in ev["steps_above_3"])
    patt = {tuple(p) for p in ev["event0_patterns"]}
    expected_patt = {(1, hold - 2)}
    ok = (wrong == 0 and got_hidden == expect_hidden and got_visible == expect_visible and long_ok
          and patt <= expected_patt and None not in found.get("hidden_type", []))
    return {"image": name, "hold": hold, "counter_share": round(share, 3), "steps_resolved": len(resolved),
            "steps_wrong": wrong, "steps_unresolved": unresolved, "hidden_type_by_k": got_hidden,
            "expected_hidden_by_k": expect_hidden, "visible_by_k": got_visible, "expected_visible_by_k": expect_visible,
            "event0_patterns": sorted(patt), "ok": ok}


def lift_scenario(params):
    import scenarios as scn
    from stimulus import uniform
    sc = scn.Scenario("H3", "lifts for the release timing", "count-0 release after a lift, from rest and from motion")
    t = scn.SETTLE_NS
    fid = 1
    for i in range(3):
        jit = int(12_000_000 * uniform(3, "h3-rest", i))
        sc.add(scn.Track(fid, t + jit, scn.Path(*scn.T1).hold(1_000_000_000), 140))
        fid += 1
        t += 1_000_000_000 + 3_000_000_000
    for i, v in enumerate((100, 200, 400)):
        jit = int(12_000_000 * uniform(3, "h3-move", i))
        p = scn.Path(60.0, scn.ROW5).line(420.0, scn.ROW5, scn.mm_s(v, params))
        sc.add(scn.Track(fid, t + jit, p, 120, 10, 5))
        fid += 1
        t += p.dur + 3_000_000_000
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
    by_frame = {f: kinds(v) for f, v in reports_by_frame(system, tap).items()}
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
    expect = RELEASE_AFTER[hold]
    checked = [l for l in lifts if l["observed_frames_after"] > 210]
    return {"image": name, "hold": hold, "lifts": lifts, "expected_count0_after": expect, "checked": len(checked),
            "ok": len(checked) >= 6 and all(l["count0_after_frames"] == expect for l in checked)}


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
            base = {"cand": [], "dmax": 0, "period": 9, "palm": 0}
            rec = {f: dict(base, frame_seq=f) for f in range(10, 13)}
            self.assertFalse(condition_holds("0", G(), rec, 12))
            rec[13] = dict(base, frame_seq=13, cand=[[5, 5, 5]])
            self.assertTrue(condition_holds("0", G(), rec, 12))
            self.assertFalse(condition_holds("a", G(), rec, 12))
            rec[11]["cand"] = [[1, 2, 3]]
            self.assertTrue(condition_holds("b", G(), rec, 12))
            self.assertFalse(condition_holds("0", G(), rec, 12))

        def test_variant_c_and_d_predictions(self):
            class G:
                first, k = 10, 6
            rec = {9: {"slots": [{"at_down": 1}], "cand": [[1, 1, 1]]}, 10: {"cand": [[1, 1, 1], [2, 2, 2]], "slots": []}}
            self.assertEqual(predict("c", G(), rec, 5)["old_misses"], 6)
            rec[9]["slots"][0]["at_down"] = 0
            self.assertEqual(predict("c", G(), rec, 5)["old_misses"], 5)
            self.assertTrue(predict("c", G(), rec, 5)["visible"])
            self.assertFalse(predict("c", G(), rec, 7)["visible"])
            rec[10]["cand"] = [[1, 1, 1]]
            self.assertEqual(predict("c", G(), rec, 5)["old_misses"], 0)
            self.assertTrue(predict("d", G(), rec, 7)["visible"])
            G.k = 8
            self.assertEqual([predict("d", G(), rec, h)["count0"] for h in (5, 6, 7)], [False, True, True])
            G.k = 12
            self.assertEqual([predict("d", G(), rec, h)["count0"] for h in (5, 6, 7)], [True, True, False])
            G.k = 6
            self.assertEqual(predict("0", G(), rec, 7), {"visible": True, "count0": False})
            self.assertEqual(predict("0", G(), rec, 6), {"visible": True, "count0": True})
            self.assertEqual(RELEASE_AFTER, {5: 2, 6: 1, 7: 200})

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
    h.add_argument("--images", default="S,S6,S7,S7-fault,S7-fault5")
    h.add_argument("--seed", type=int, default=1)
    w = sub.add_parser("w5b")
    w.add_argument("--images", default="S,S7")
    w.add_argument("--reps", type=int, default=2)
    w.add_argument("--seed", type=int, default=1)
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
                                                    "k_without_valid_gap", "n_excluded", "excluded_count_as_mismatch",
                                                    "no_prediction", "frames_reached",
                                                    "frames_needed")}))
                for k, row in r["by_k"].items():
                    print(f"   k={k:>2} gaps {row['gaps']} valid {row['valid']} visible {row['visible']}/{row['predicted_visible']} "
                          f"count0 {row['count0']}/{row['predicted_count0']} no prediction {row['no_prediction']}")
                results.append(r)
        tag = f"{args.reps}-{args.images.replace(',', '+')}-{args.variants.replace(',', '')}"
        print(write_report(f"gaps-{tag}", {**meta, "results": results}))
        return 1 if bad else 0
    if args.cmd == "w5b":
        results = [run_w5b(name, imgs[name], args.reps, args.seed, params) for name in args.images.split(",")]
        for r in results:
            print(json.dumps(r))
        print(write_report(f"w5b-{args.reps}", {**meta, "results": results}))
        return 0 if all(r["ok"] for r in results) else 1
    if args.cmd == "h3":
        results = [run_h3(name, imgs[name], args.seed, params) for name in args.images.split(",")]
        for r in results:
            print(json.dumps(r))
        print(write_report("h3", {**meta, "results": results}))
        fault = [r for r in results if r["image"].startswith("S7-fault")]
        normal = [r for r in results if not r["image"].startswith("S7-fault")]
        ok = all(r["ok"] for r in normal) and all(not r["ok"] for r in fault)
        return 0 if ok else 1
    return 2


if __name__ == "__main__":
    sys.exit(main())

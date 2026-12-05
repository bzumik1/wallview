import argparse
import itertools
import json
import os
import re
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_pilot as cp

DUMPS = ("U13a", "U13b", "U13c", "U14", "U15")


def is_early_r4(runs, u):
    return runs[u]["item"][1] == "4" and runs[u]["item"][4] == "early"


def ms(a, b):
    return (int(b) - int(a)) / 1e6


def label_items(its):
    labels, r4, r13 = [], 3, iter("abc")
    for it in its:
        if it[0] != "record":
            labels.append(None)
        elif it[1] == "4":
            labels.append("U%d" % r4)
            r4 += 1
        elif it[1] == "1" and it[4] == "early":
            labels.append("U13" + next(r13))
        elif it[1] == "15":
            labels.append("U14")
        elif it[1] == "1":
            labels.append("U15")
        elif it[1] == "0":
            labels.append("U16")
        else:
            labels.append(None)
    return labels


def load(run):
    runs = {}
    its = cp.items(run)
    for n, (it, lab) in enumerate(zip(its, label_items(its)), 1):
        rows = cp.lines_of(os.path.join(run, "out", "%d-%d.txt" % (n, cp.last_try(run, n))))
        if lab and rows is not None:
            end = next(i for i, f in enumerate(rows) if f[0] == "T" and f[3] == "end")
            runs[lab] = {"rows": rows[: end + 1], "end": rows[end], "item": it}
    return runs


def end_fields(run):
    return dict(x.split("=", 1) for x in run["end"][6:] if "=" in x)


def plines(run, modes="145"):
    return [f for f in run["rows"] if f[0] == "P" and f[1] in modes]


def first_after(rows, i, kind):
    return next((f for f in rows[i + 1:] if f[0] == kind), None)


def dumps_with_counter(run):
    rows = run["rows"]
    return [(f, first_after(rows, i, "C")) for i, f in enumerate(rows) if f[0] == "P" and f[1] in "15"]


def stats(xs):
    return "median %.3f min %.3f max %.3f n %d" % (statistics.median(xs), min(xs), max(xs), len(xs))


def inside(xs, lo, hi):
    return sum(lo <= x <= hi for x in xs)


def interval_outcomes(xs, preds):
    out = {}
    for var, p in preds.items():
        lo, hi = p["tolerance_ms"]
        n = inside(xs, lo, hi)
        out[var] = "hit" if n == len(xs) else "miss (%d of %d outside [%.1f, %.1f])" % (len(xs) - n, len(xs), lo, hi)
    return out


def all_files(run_dir):
    out = []
    for name in sorted(os.listdir(os.path.join(run_dir, "out"))):
        out.append(cp.lines_of(os.path.join(run_dir, "out", name)) or [])
    return out


def post_reset_d(run_dir):
    ds = []
    for rows in all_files(run_dir):
        for part in cp.runs_after_resets(rows):
            d = next((f for f in part if f[0] == "D"), None)
            if d:
                ds.append(d)
    return ds


def hb(f):
    return bytes.fromhex(f[7])


def sim_entries(run_dir, runs, preds):
    e = {x["id"]: x for x in preds["entries"]}
    res = []
    r4 = ["U%d" % k for k in range(3, 13)]
    snaps_from = r4 + [u for u in DUMPS if u in runs]

    counts = {u: len(plines(runs[u], "4")) for u in snaps_from if u in runs}
    res.append(("SIM-U3-1", "P 4 per run: %s" % " ".join("%s=%d" % kv for kv in counts.items()),
                {"all": "hit" if set(counts.values()) == {1} else "miss"}))

    p4 = [f for u in snaps_from if u in runs for f in plines(runs[u], "4")]
    good = 0
    for f in p4:
        b = hb(f)
        o = 104 if b[104:107] == b"\xb4\x00\x40" else 103
        good += b[o:o + 11] == bytes([0xB4, 0, 0x40, 0x0A, 0x0C, 0x15, 3, b[o + 19 + 12], 4, 0x14, 6])
    res.append(("SIM-U3-2", "%d of %d snapshots match" % (good, len(p4)),
                {"all": "hit" if good == len(p4) else "miss"}))

    early, late = [], []
    for u in snaps_from:
        if u not in runs:
            continue
        rows = runs[u]["rows"]
        ks = [i for i, f in enumerate(rows) if f[0] == "K" and f[2] == "d10c" and f[3] == "sent"]
        if ks:
            r = first_after(rows, ks[-1], "R")
            (early if is_early_r4(runs, u) else late).append(ms(rows[ks[-1]][1], r[1]))
    p = e["SIM-U3-3"]["predictions"]
    lo_e, hi_e = p["early-entry record 4 (all variants)"]["tolerance_ms"]
    lo_l, hi_l = p["late-entry record 4 and every end snapshot (all variants)"]["tolerance_ms"]
    ne, nl = len(early) - inside(early, lo_e, hi_e), len(late) - inside(late, lo_l, hi_l)
    res.append(("SIM-U3-3", "early %s [%s]; late+end %s [%s]" % (
        stats(early), " ".join("%.2f" % x for x in early), stats(late), " ".join("%.2f" % x for x in late)),
        {"all early": "hit" if not ne else "miss (%d of %d outside)" % (ne, len(early)),
         "all late+end": "hit" if not nl else "miss (%d of %d outside)" % (nl, len(late))}))

    ds = post_reset_d(run_dir)
    d56 = sorted({f[3][10:14] for f in ds})
    res.append(("SIM-U3-4", "%d post-reset D lines, D005D006 values %s" % (len(ds), d56),
                {"all": "hit" if d56 == ["00ab"] else "miss"}))
    d14 = [f[3][2:10] for f in ds]
    distinct = sorted(set(d14))
    res.append(("SIM-U3-5", "%d D lines, D001-D004 distinct values %s" % (len(d14), distinct),
                {"RZ": "hit" if distinct == ["00000000"] else "miss",
                 "RK": "hit" if len(distinct) == 1 else "miss",
                 "RR": "hit" if len(distinct) == len(d14) else "miss"}))

    if "U13a" in runs:
        rows = runs["U13a"]["rows"]
        i = next(i for i, f in enumerate(rows) if f[0] == "P" and f[1] == "1")
        c = int(first_after(rows, i, "C")[3])
        rr = "hit" if c == 5 else ("miss at the stated value; inside the 3/256 tail (6 or 7)" if c in (6, 7) else "miss")
        res.append(("SIM-U3-6", "U13a first C after first P 1 = %d" % c,
                    {"RZ": "hit" if c == 7 else "miss", "RR": rr, "RK": "consistent" if c in (5, 6, 7) else "miss"}))
    else:
        res.append(("SIM-U3-6", "not measured", {}))

    f4 = {u: end_fields(runs[u]).get("frame4") for u in ("U13a", "U13b", "U13c") if u in runs}
    res.append(("SIM-U3-7", "frame4 %s (%d of 3 runs ran)" % (" ".join("%s=%s" % kv for kv in f4.items()), len(f4)),
                {"RZ": "hit" if set(f4.values()) == {"no"} else "miss",
                 "RR": "hit" if f4.get("U13a") == "yes" else "miss (probability 3/256 under RR)",
                 "RK": "not predicted"}))

    steps, after_m = [], 0
    for u in DUMPS:
        if u not in runs:
            continue
        rows = runs[u]["rows"]
        idx = [i for i, f in enumerate(rows) if f[0] == "P" and f[1] in "15"]
        for a, b in zip(idx, idx[1:]):
            if any(f[0] == "M" for f in rows[a:b]):
                after_m += 1
                continue
            steps.append(int(first_after(rows, b, "C")[3]) - int(first_after(rows, a, "C")[3]))
    hist = sorted((s, steps.count(s)) for s in set(steps))
    res.append(("SIM-U3-8", "steps %s, pairs after an M line %d" % (hist, after_m),
                {"all": "hit" if set(steps) == {3} else "miss"}))

    gaps, split = {}, {}
    for u in ("U14", "U15"):
        if u in runs:
            d = dumps_with_counter(runs[u])
            gaps[u] = [ms(a[4], b[2]) for (a, _), (b, _) in zip(d, d[1:])]
            for name, keep in (("counter<200", lambda c: c < 200), ("counter>=200", lambda c: c >= 200)):
                split.setdefault(name, []).extend(
                    ms(a[4], b[2]) for (a, c), (b, _) in zip(d, d[1:]) if keep(int(c[3])))
    pooled = [g for v in gaps.values() for g in v]
    med = {u: statistics.median(v) for u, v in gaps.items()}
    med["pooled"] = statistics.median(pooled)
    out9 = {}
    for var, p in e["SIM-U3-9"]["predictions"].items():
        lo, hi = p["tolerance_ms"]
        bad = [k for k, v in med.items() if not lo <= v <= hi]
        out9[var] = "hit" if not bad else "miss (%s)" % ", ".join(bad)
    res.append(("SIM-U3-9", "medians %s; U14 %s; U15 %s; not scored, split by the counter after dump k: %s" % (
        " ".join("%s %.3f" % kv for kv in med.items()), stats(gaps["U14"]), stats(gaps["U15"]),
        "; ".join("%s %s" % (k, stats(v)) for k, v in split.items())), out9))

    lines10 = [f for u in r4 + list(DUMPS) if u in runs for f in plines(runs[u])]
    missing = sum(f[5] == "0" for f in lines10)
    falls = [ms(f[4], f[5]) for f in lines10 if f[5] != "0"]
    by_mode = {m: [ms(f[4], f[5]) for f in lines10 if f[1] == m and f[5] != "0"] for m in "145"}
    o10 = interval_outcomes(falls, e["SIM-U3-10"]["predictions"])
    if missing:
        o10 = {k: "miss (%d missing falls)" % missing for k in o10}
    res.append(("SIM-U3-10", "%s, missing %d; P1 %s; P4 %s; P5 %s" % (
        stats(falls), missing, stats(by_mode["1"]), stats(by_mode["4"]), stats(by_mode["5"])), o10))

    nlines = len(lines10)
    shift = sum(int(end_fields(runs[u]).get("shift1", "-1")) for u in r4 + list(DUMPS) if u in runs)
    vshift = sum(1 for u in runs for f in runs[u]["rows"] if f[0] == "V" and f[2] == "shift1")
    unclassified = sum(f[1] == "0" for u in runs for f in runs[u]["rows"] if f[0] == "P")
    aligned = shift == 0 and vshift == 0 and unclassified == 0
    res.append(("SIM-U3-11", "%d P lines, sum shift1=%d, V shift1 lines %d, P 0 lines %d" % (
        nlines, shift, vshift, unclassified),
        {"S0": "hit" if aligned else "miss", "S1": "hit" if shift == nlines and nlines else "miss",
         "S2": "hit" if aligned else "miss"}))

    with open(os.path.join(run_dir, "guard.log")) as fh:
        log = fh.read()
    rcs = re.findall(r" item (\d+) try (\d+) rc (\d+):", log)
    bad = [r for r in rcs if r[2] != "0"]
    res.append(("SIM-U3-12", "%d items, rc %s" % (len(rcs), sorted({r[2] for r in rcs})),
                {"all": "hit" if rcs and not bad else "miss %s" % bad}))

    if "U16" in runs:
        rows = runs["U16"]["rows"]
        fs = [f for f in rows if f[0] == "F"]
        res.append(("SIM-U3-13", "U16 INT falls after the post-reset pulse = %d" % (len(fs) - 1),
                    {"all": "hit" if len(fs) == 1 else "miss"}))
    else:
        res.append(("SIM-U3-13", "not measured", {}))

    joint = {}
    for var in ("S0", "S1", "S2"):
        ok = all(o.get(var) == "hit" for i, _, o in res if i in ("SIM-U3-9", "SIM-U3-10", "SIM-U3-11"))
        joint[var] = "consistent" if ok else "fails"
    if joint["S2"] == "consistent" and joint["S0"] == joint["S1"] == "fails":
        verdict = "S2 not refuted"
    elif "consistent" not in joint.values():
        verdict = "STOP model miss"
    else:
        verdict = "see variants"
    res.append(("SIM-U3 joint STOP", verdict, joint))

    m1 = [ms(f[3], f[4]) for u in DUMPS if u in runs for f in plines(runs[u], "15")]
    res.append(("SIM-U3-M1", "req_end to read_end %s" % stats(m1), {}))
    m2 = [ms(f[1], f[2]) for rows in all_files(run_dir) for f in rows if f[0] == "D"]
    res.append(("SIM-U3-M2", "D read_start to read_end %s" % stats(m2), {}))
    m3 = []
    for u in ("U14", "U15"):
        if u in runs:
            pc = dumps_with_counter(runs[u])
            sp = [ms(a[4], b[4]) for (a, _), (b, _) in zip(pc, pc[1:])]
            rate = (int(pc[-1][1][3]) - int(pc[0][1][3])) / ms(pc[0][1][1], pc[-1][1][1]) * 1000
            m3.append("%s spacing %s, counter %.2f frames/s" % (u, stats(sp), rate))
    res.append(("SIM-U3-M3", "; ".join(m3), {}))
    return res


def share(xs):
    return sum(xs) / len(xs) if xs else float("nan")


def r2_entries(d270):
    res = []
    m1 = [hb(f) for f, c in d270 if f[1] == "1" and c is not None and int(c[3]) - 1 >= 5]
    if m1:
        means = [statistics.fmean(b[i] for b in m1) for i in range(104)]
        s = share([175 <= m <= 205 for m in means])
        res.append(("P-R2-1", "%d mode-1 dumps frame>=5, share of nodes 175..205 %.3f (means %.1f..%.1f)" % (
            len(m1), s, min(means), max(means)), "hit" if s >= 0.95 else "miss"))
    else:
        res.append(("P-R2-1", "no mode-1 dumps with a counter and frame>=5", "not measured"))

    dthr = [hb(f)[211] for f, _ in d270]
    s = share([x == 37 for x in dthr])
    res.append(("P-R2-2", "%d dumps, detect_thr==37 share %.4f, values %s" % (len(dthr), s, sorted(set(dthr))),
                "hit" if s >= 0.95 else "miss"))

    m5 = [hb(f) for f, _ in d270 if f[1] == "5"]
    if m5:
        conv_nodes, nzrows, alln = [], [], []
        for b in m5:
            d = [(b[i] | b[104 + i] << 8) - (65536 if b[104 + i] & 0x80 else 0) for i in range(104)]
            rows = [d[r * 8:r * 8 + 8] for r in range(13)]
            nz = [r for r in rows if any(r)]
            nzrows.append(len(nz))
            conv_nodes += [abs(x) <= 2 for r in nz for x in r]
            alln += [abs(x) <= 2 for x in d]
        sc, sa = share(conv_nodes), share(alln)
        hist = sorted((k, nzrows.count(k)) for k in set(nzrows))
        res.append(("P-R2-3", "%d mode-5 dumps, nonzero rows per dump %s; |d|<=2 share in nonzero rows %.4f "
                    "(all nodes %.4f)" % (len(m5), hist, sc, sa),
                    "hit" if max(nzrows) <= 7 and sc >= 0.99 else "miss"))
    else:
        res.append(("P-R2-3", "no mode-5 dumps", "not measured"))

    lm = [x for f, _ in d270 for x in hb(f)[262:270]]
    s = share([4 <= x <= 12 for x in lm])
    res.append(("P-R2-4", "%d column-dumps, share 4..12 %.4f, range %d..%d" % (len(lm), s, min(lm), max(lm)),
                "hit" if s >= 0.90 else "miss"))
    ln = [hb(f)[254:262] for f, _ in d270]
    s = share([max(b) < 8 for b in ln])
    res.append(("P-R2-5", "%d dumps, all columns <8 share %.4f, max %d" % (len(ln), s, max(max(b) for b in ln)),
                "hit" if s >= 0.95 else "miss"))
    return res


def signal_entries(runs, preds):
    res = []
    snap = {u: hb(plines(runs[u], "4")[0]) for u in ["U%d" % k for k in range(3, 13)] if u in runs}
    comp = {u: [x & 0x3F for x in b[:104]] for u, b in snap.items()}
    lcal = {u: list(b[123:136]) for u, b in snap.items()}
    early = [u for u in snap if is_early_r4(runs, u)]
    late = [u for u in snap if not is_early_r4(runs, u)]

    s1 = {u: share([1 <= c <= 62 for c in comp[u]]) for u in early}
    s1_late = min(share([1 <= c <= 62 for c in comp[u]]) for u in late)
    res.append(("P-R1-1", "min share over early snapshots %.3f (late %.3f)" % (min(s1.values()), s1_late),
                "hit" if min(s1.values()) >= 0.90 else "miss"))

    allcal = [v for u in snap for v in lcal[u]]
    res.append(("P-R1-2", "line_cal range %d..%d over %d snapshots" % (min(allcal), max(allcal), len(snap)),
                "hit" if all(1 <= v <= 254 for v in allcal) else "miss"))

    def near(a, b):
        return share([abs(x - y) <= 1 for x, y in zip(a, b)])

    p3 = [near(comp[a], comp[b]) for a, b in itertools.combinations(early, 2)]
    res.append(("P-R1-3", "min pairwise share +-1 over %d early pairs %.3f" % (len(p3), min(p3)),
                "hit" if min(p3) >= 0.90 else "miss"))

    pc = [near(comp[a], comp[b]) for a in early for b in late]
    pl = [near(lcal[a], lcal[b]) for a in early for b in late]

    def med(us, d):
        return [statistics.median(d[u][i] for u in us) for i in range(len(d[us[0]]))]

    mc = near(med(early, comp), med(late, comp))
    ml = near(med(early, lcal), med(late, lcal))
    res.append(("P-R1-4", "every early-late pair: comp min %.3f, line_cal min %.3f; per-node medians: comp %.3f, "
                "line_cal %.3f" % (min(pc), min(pl), mc, ml),
                "hit" if min(pc) >= 0.90 and min(pl) >= 0.90 else "miss"))

    d270 = [(f, c) for u in DUMPS if u in runs for f, c in dumps_with_counter(runs[u]) if f[6] == "270"]
    res += r2_entries(d270)

    if "U16" in runs:
        rows = runs["U16"]["rows"]
        nd = sum(f[0] == "D" for f in rows) - 1
        nw = sum(f[0] == "W" for f in rows)
        res.append(("P-R3-1", "U16 reports after the release report %d, W lines %d, %s" % (
            nd, nw, "touch=" + end_fields(runs["U16"]).get("touch", "?")), "hit" if nd == 0 and nw == 0 else "miss"))
    else:
        res.append(("P-R3-1", "no U16", "not measured"))
    other = [x["id"] for x in preds["entries"] if not re.match(r"R[123]\b", x["data"])]
    res.append((" ".join(other), "not measured (data not in batch U)", ""))
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("--sim", required=True)
    ap.add_argument("--signal", required=True)
    a = ap.parse_args()
    runs = load(a.run)
    print("runs: %s" % " ".join("%s=%s" % (u, " ".join(r["item"])) for u, r in runs.items()))
    with open(a.sim) as fh:
        sim = json.load(fh)
    with open(a.signal) as fh:
        signal = json.load(fh)
    for i, meas, outc in sim_entries(a.run, runs, sim):
        print("%s | %s | %s" % (i, meas, "; ".join("%s: %s" % kv for kv in outc.items()) or "outside the gate"))
    for i, meas, outc in signal_entries(runs, signal):
        print("%s | %s | %s" % (i, meas, outc))


if __name__ == "__main__":
    main()

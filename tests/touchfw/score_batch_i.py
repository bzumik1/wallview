import argparse
import json
import os
import re
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_pilot as cp
import score_batch_u as su

RUNS = ("I-1", "I-15")
FALL_BEFORE_READ_END_NS = 500000
REFUTE_SPACING_MS = 45.0
P_FIELDS = 8
R2_IDS = ("P-R2-1", "P-R2-2", "P-R2-3", "P-R2-4", "P-R2-5")
R2_V5_IDS = ("P-R2-1a", "P-R2-1b", "P-R2-1c")
R2_V6_IDS = ("P-R2-1a", "P-R2-1d", "P-R2-1c")


def label(it):
    if it[0] == "record" and len(it) > 4 and it[1] in ("1", "15") and it[4] == "late":
        return "I-" + it[1]
    return None


def load(run):
    runs = {}
    for n, it in enumerate(cp.items(run), 1):
        lab = label(it)
        if not lab:
            continue
        if lab in runs:
            sys.exit("more than one %s item in %s" % (lab, run))
        last = cp.last_try(run, n)
        rows = cp.lines_of(os.path.join(run, "out", "%d-%d.txt" % (n, last)))
        if rows is None and last == 1:
            continue
        rows = rows or []
        earlier = [cp.lines_of(os.path.join(run, "out", "%d-%d.txt" % (n, t))) or [] for t in range(1, last)]
        end = next((i for i, f in enumerate(rows) if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)
        runs[lab] = {"rows": rows if end is None else rows[: end + 1],
                     "end": None if end is None else rows[end], "item": it, "n": n, "try": last,
                     "earlier": earlier}
    return runs


def whole(f):
    return f[0] != "P" or len(f) >= P_FIELDS


def dumps(rows):
    idx = [i for i, f in enumerate(rows) if f[0] == "P" and whole(f)]
    out = []
    for j, i in enumerate(idx):
        if rows[i][1] not in "15":
            continue
        stop = idx[j + 1] if j + 1 < len(idx) else len(rows)
        c = next((f for f in rows[i + 1:stop] if f[0] == "C"), None)
        out.append((i, rows[i], c))
    return out


def end_shift(rows):
    end = next((f for f in rows if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)
    if end is None:
        return None
    return dict(x.split("=", 1) for x in end[6:] if "=" in x).get("shift1")


def within(x, iv):
    return iv[0] <= x <= iv[1]


def exact(ok):
    return "hit" if ok else "miss"


def entry(preds, eid):
    return next(x for x in preds["entries"] if x["id"] == eid)


def snapshot_fixed(b):
    return (len(b) >= 136 and b[104:111] == bytes([0xB4, 0, 0x40, 0x0A, 0x0C, 0x15, 3])
            and b[112:115] == bytes([4, 0x14, 6]))


def snapshot_ok(b):
    return snapshot_fixed(b) and b[111] == b[135]


def end_snapshot_time(rows):
    ks = [i for i, f in enumerate(rows) if f[0] == "K" and f[2] == "d10c" and f[3] == "sent"]
    if not ks:
        return None, "no K d10c", 0
    k = ks[-1]
    p = next((f for f in reversed(rows[:k]) if f[0] == "P" and f[1] in "15" and whole(f)), None)
    if p is None:
        return None, "no P 1 or P 5 before K d10c", len(ks)
    floor = int(p[4]) - FALL_BEFORE_READ_END_NS
    fall = min((int(f[1]) for f in rows if f[0] == "F" and int(f[1]) >= floor), default=None)
    r = su.first_after(rows, k, "R")
    if fall is None:
        return None, "no fall", len(ks)
    if fall > int(rows[k][1]):
        return None, "the dump's fall is missing (first F after K d10c)", len(ks)
    if r is None:
        return None, "no R after K d10c", len(ks)
    return (su.ms(fall, r[1]), su.ms(fall, rows[k][1])), None, len(ks)


def gap_pairs(rows):
    d = dumps(rows)
    return [(su.ms(a[4], b[2]), int(ca[3]) if ca else None, int(cb[3]) if cb else None)
            for (_, a, ca), (_, b, cb) in zip(d, d[1:])]


def snapshot_counter(rows):
    ks = [i for i, f in enumerate(rows) if f[0] == "K" and f[2] == "d10c" and f[3] == "sent"]
    if not ks:
        return None
    p4 = next((i for i in range(ks[-1] + 1, len(rows)) if rows[i][0] == "P"), None)
    if p4 is None or rows[p4][1] != "4" or not whole(rows[p4]):
        return None
    for f in rows[p4 + 1:]:
        if f[0] == "P":
            return None
        if f[0] == "C":
            return int(f[3])
    return None


def sim_entries(run_dir, runs, preds):
    PFX = preds["entries"][0]["id"].rsplit("-", 1)[0]
    ids = {x["id"] for x in preds["entries"]}
    res = []
    missing_data = ["%s run missing" % u for u in RUNS if u not in runs]

    counts = {u: len(su.plines(runs[u], "4")) for u in RUNS if u in runs}
    res.append((PFX + "-1", "P 4 per run: %s" % " ".join("%s=%d" % kv for kv in counts.items()),
                {"S2+RK": exact(len(counts) == len(RUNS) and set(counts.values()) == {1})}))

    p4 = [su.hb(f) for u in RUNS if u in runs for f in su.plines(runs[u], "4") if whole(f)]
    if PFX + "-2b" in ids:
        good = sum(snapshot_fixed(b) for b in p4)
        res.append((PFX + "-2", "%d of %d snapshots with the fixed bytes" % (good, len(p4)),
                    {"S2+RK": exact(p4 and good == len(p4))}))
        same = sum(len(b) >= 136 and b[111] == b[135] for b in p4)
        res.append((PFX + "-2b", "%d of %d snapshots with byte 111 equal to byte 135" % (same, len(p4)),
                    {"panel": exact(p4 and same == len(p4))}))
    else:
        good = sum(snapshot_ok(b) for b in p4)
        res.append((PFX + "-2", "%d of %d snapshots match" % (good, len(p4)),
                    {"S2+RK": exact(p4 and good == len(p4))}))

    e3 = entry(preds, PFX + "-3")
    meas, out = [], {}
    for u in RUNS:
        if u not in runs:
            out[u] = "miss (run missing)"
            continue
        t, why, nk = end_snapshot_time(runs[u]["rows"])
        if t is None:
            meas.append("%s %s" % (u, why))
            out[u] = "miss (%s)" % why
            continue
        val, k_after = t
        iv, parity = e3["tolerance_ms"], ""
        if "tolerance_ms_odd" in e3:
            counter = snapshot_counter(runs[u]["rows"])
            if counter is None:
                meas.append("%s %.3f ms, no counter after the P 4 line" % (u, val))
                out[u] = "miss (no counter after the P 4 line)"
                continue
            if counter % 2:
                iv = e3["tolerance_ms_odd"]
            parity = ", counter %d %s" % (counter, "odd" if counter % 2 else "even")
        meas.append("%s %.3f ms (K d10c %.3f ms after the fall, %d K d10c lines%s)" % (u, val, k_after, nk, parity))
        if k_after > iv[0]:
            out[u] = "reported, not scored (late K d10c)"
        else:
            out[u] = "hit" if within(val, iv) else "miss"
    res.append((PFX + "-3", "; ".join(meas), out))

    ds = su.post_reset_d(run_dir)
    d56 = sorted({f[3][10:14] for f in ds})
    res.append((PFX + "-4", "%d post-reset D lines, D005D006 values %s" % (len(ds), d56),
                {"S2+RK": exact(d56 == ["00ab"])}))
    d14 = sorted({f[3][2:10] for f in ds})
    res.append((PFX + "-5", "%d post-reset D lines, D001-D004 distinct values %s" % (len(ds), d14),
                {"S2+RK": "hit" if len(d14) == 1 else ("miss (no D lines)" if not d14 else "miss")}))

    steps, after_m, no_c = [], 0, 0
    for u in RUNS:
        if u not in runs:
            continue
        rows = runs[u]["rows"]
        d = dumps(rows)
        for (ia, _, ca), (ib, _, cb) in zip(d, d[1:]):
            if ca is None or cb is None:
                no_c += 1
            elif any(f[0] == "M" for f in rows[ia:ib]):
                after_m += 1
            else:
                steps.append(int(cb[3]) - int(ca[3]))
    hist = sorted((s, steps.count(s)) for s in set(steps))
    res.append((PFX + "-8", "steps %s, pairs across an M line %d (not scored), pairs without a counter %d" % (
        hist, after_m, no_c), {"S2+RK": exact(steps and set(steps) == {3} and not no_c)}))

    refuted_by_spacing = []
    for eid, regime in ((PFX + "-9a", "below"), (PFX + "-9b", "from"), (PFX + "-9c", "all")):
        iv = entry(preds, eid)["tolerance_ms"]
        meas, out = [], {}
        for u in RUNS:
            if u not in runs:
                out[u] = "miss (run missing)"
                continue
            d = dumps(runs[u]["rows"])
            pairs = [(su.ms(a[4], b[2]), c) for (_, a, c), (_, b, _) in zip(d, d[1:])]
            no_counter = sum(c is None for _, c in pairs) if regime != "all" else 0
            if regime == "all":
                gaps = [g for g, _ in pairs]
            elif regime == "below":
                gaps = [g for g, c in pairs if c is not None and int(c[3]) < 200]
            else:
                gaps = [g for g, c in pairs if c is not None and int(c[3]) >= 200]
            if not gaps:
                meas.append("%s no gaps" % u)
                out[u] = "miss (no gaps)"
                missing_data.append("%s %s: no gaps" % (eid, u))
                continue
            med = statistics.median(gaps)
            meas.append("%s median %.3f (%s, %d gaps without a counter)" % (u, med, su.stats(gaps), no_counter))
            if no_counter:
                out[u] = "miss (%d gaps without a counter)" % no_counter
                missing_data.append("%s %s: %d gaps without a counter" % (eid, u, no_counter))
            else:
                out[u] = "hit" if within(med, iv) else "miss"
            if med > REFUTE_SPACING_MS:
                refuted_by_spacing.append("%s %s" % (eid, u))
        res.append((eid, "; ".join(meas), out))

    gated = [PFX + "-3", PFX + "-9a", PFX + "-9b", PFX + "-9c"]
    for eid, below, odd in ((PFX + "-13a", True, 0), (PFX + "-13b", True, 1), (PFX + "-13c", False, 0),
                            (PFX + "-13d", False, 1)):
        if eid not in ids:
            continue
        gated.append(eid)
        iv = entry(preds, eid)["tolerance_ms"]
        meas, out = [], {}
        for u in RUNS:
            if u not in runs:
                out[u] = "miss (run missing)"
                continue
            pairs = gap_pairs(runs[u]["rows"])
            no_counter = sum(ca is None or cb is None for _, ca, cb in pairs)
            gaps = [g for g, ca, cb in pairs if ca is not None and cb is not None
                    and (ca < 200) == below and cb % 2 == odd]
            if not gaps:
                meas.append("%s no gaps" % u)
                out[u] = "miss (no gaps)"
                continue
            med = statistics.median(gaps)
            meas.append("%s median %.3f (%s, %d gaps without a counter)" % (u, med, su.stats(gaps), no_counter))
            if no_counter:
                out[u] = "miss (%d gaps without a counter)" % no_counter
            else:
                out[u] = "hit" if within(med, iv) else "miss"
        res.append((eid, "; ".join(meas), out))
    if PFX + "-14" in ids:
        gated.append(PFX + "-14")
        e14 = entry(preds, PFX + "-14")
        cut = e14["cut_ms"]
        meas, out = [], {}
        for u in RUNS:
            if u not in runs:
                out[u] = "miss (run missing)"
                continue
            pairs = gap_pairs(runs[u]["rows"])
            no_counter = sum(ca is None or cb is None for _, ca, cb in pairs)
            ok = [(g > cut["below" if ca < 200 else "from"]) == bool(cb % 2) for g, ca, cb in pairs
                  if ca is not None and cb is not None]
            if not ok:
                meas.append("%s no gaps" % u)
                out[u] = "miss (no gaps)"
                continue
            share = sum(ok) / len(ok)
            meas.append("%s %d of %d gaps follow the parity, share %.4f (%d gaps without a counter)" % (
                u, sum(ok), len(ok), share, no_counter))
            if no_counter:
                out[u] = "miss (%d gaps without a counter)" % no_counter
            else:
                out[u] = "hit" if share >= e14["min_share"] else "miss"
        res.append((PFX + "-14", "; ".join(meas), out))

    all_rows =[rows for u in RUNS if u in runs for rows in runs[u]["earlier"] + [runs[u]["rows"]]]
    earlier = sum(len(runs[u]["earlier"]) for u in RUNS if u in runs)
    lines10 = [f for rows in all_rows for f in rows if f[0] == "P" and len(f) > 1 and f[1] in "145"]
    torn = sum(not whole(f) for f in lines10)
    lines10 = [f for f in lines10 if whole(f)]
    missing = sum(f[5] == "0" for f in lines10) + torn
    falls = [su.ms(f[4], f[5]) for f in lines10 if f[5] != "0"]
    iv = entry(preds, PFX + "-10")["tolerance_ms"]
    outside = sum(not within(x, iv) for x in falls)
    by_mode = {m: [su.ms(f[4], f[5]) for f in lines10 if f[1] == m and f[5] != "0"] for m in "145"}
    res.append((PFX + "-10", "%s, missing %d (torn lines %d), outside %d, earlier tries included %d; %s" % (
        su.stats(falls) if falls else "no falls", missing, torn, outside, earlier,
        "; ".join("P%s %s" % (m, su.stats(v)) for m, v in by_mode.items() if v)),
        {"S2+RK": exact(not missing and not outside) if lines10 else "miss (missing data)"}))
    if not lines10:
        missing_data.append(PFX + "-10: no P lines")

    p_all = [f for rows in all_rows for f in rows if f[0] == "P"]
    shifts = [end_shift(rows) for rows in all_rows]
    shifted = sum(s not in (None, "0") for s in shifts)
    no_end = sum(s is None for s in shifts)
    vshift = sum(1 for rows in all_rows for f in rows if f[0] == "V" and len(f) > 2 and f[2] == "shift1")
    unclassified = sum(len(f) > 1 and f[1] == "0" for f in p_all)
    shift_seen = shifted or vshift or unclassified
    if shift_seen:
        o11 = "miss"
    elif no_end or not p_all or len(runs) < len(RUNS):
        o11 = "miss (missing data)"
        if no_end:
            missing_data.append(PFX + "-11: %d tries without an end line" % no_end)
        elif not p_all:
            missing_data.append(PFX + "-11: no P lines")
    else:
        o11 = "hit"
    res.append((PFX + "-11", "%d P lines in %d tries, end lines with shift1>0 %d, without an end line %d, "
                "V shift1 lines %d, P 0 lines %d" % (len(p_all), len(all_rows), shifted, no_end, vshift,
                                                       unclassified), {"S2+RK": o11}))

    try:
        with open(os.path.join(run_dir, "guard.log")) as fh:
            rcs = re.findall(r" item (\d+) try (\d+) rc (\d+):", fh.read())
    except OSError:
        rcs = []
    rc_of = {(int(n), int(t)): rc for n, t, rc in rcs}
    bad = [r for r in rcs if r[2] != "0"]
    reasons, item_rc = {}, {}
    for u in RUNS:
        if u in runs:
            e = runs[u]["end"]
            reasons[u] = "none" if e is None else " ".join(e[4:6])
            item_rc[u] = rc_of.get((runs[u]["n"], runs[u]["try"]), "none")
    want = {u: "count " + runs[u]["item"][3] for u in RUNS if u in runs}
    ok12 = (rcs and not bad and len(reasons) == len(RUNS) and reasons == want
            and set(item_rc.values()) == {"0"})
    res.append((PFX + "-12", "%d rc lines, rc %s; record items rc %s; end %s; earlier tries %d" % (
        len(rcs), sorted({r[2] for r in rcs}), " ".join("%s=%s" % kv for kv in item_rc.items()),
        " ".join("%s=%s" % kv for kv in reasons.items()), earlier), {"S2+RK": exact(ok12)}))

    outc = {i: o for i, _, o in res}
    s2_refuted = []
    if shift_seen:
        s2_refuted.append(PFX + "-11")
    if outc[PFX + "-10"]["S2+RK"] == "miss":
        s2_refuted.append(PFX + "-10")
    s2_refuted += refuted_by_spacing
    if s2_refuted:
        s2 = ("refuted by %s" % ", ".join(s2_refuted), "refuted")
    elif missing_data:
        s2 = ("not refuted on the data present; missing data: %s" % "; ".join(missing_data), "not decided")
    else:
        s2 = ("not refuted", "not refuted")
    res.append((PFX + " S2", s2[0], {"S2": s2[1]}))
    rk = "refuted" if len(d14) > 1 else ("not decided (no D lines)" if not d14 else "not refuted")
    res.append((PFX + " RK", PFX + "-5 %s" % outc[PFX + "-5"]["S2+RK"], {"RK": rk}))
    time_misses = ["%s %s" % (i, u) for i in gated
                   for u, o in outc[i].items()
                   if o.startswith("miss") and "%s %s" % (i, u) not in refuted_by_spacing]
    res.append((PFX + " time model", "misses below the refutation bound: %s" % (", ".join(time_misses) or "none"),
                {}))

    m1 = [su.ms(f[3], f[4]) for u in RUNS if u in runs for _, f, _ in dumps(runs[u]["rows"])]
    res.append(("M1", "req_end to read_end %s" % (su.stats(m1) if m1 else "no dumps"), {}))
    m2 = [su.ms(f[1], f[2]) for rows in su.all_files(run_dir) for f in rows if f[0] == "D"]
    res.append(("M2", "D read_start to read_end %s" % (su.stats(m2) if m2 else "no D lines"), {}))
    m3 = []
    for u in RUNS:
        if u not in runs:
            continue
        pc = [(f, c) for _, f, c in dumps(runs[u]["rows"]) if c is not None]
        if len(pc) < 2:
            continue
        sp = [su.ms(a[4], b[4]) for (a, _), (b, _) in zip(pc, pc[1:])]
        rate = (int(pc[-1][1][3]) - int(pc[0][1][3])) / su.ms(pc[0][1][1], pc[-1][1][1]) * 1000
        m3.append("%s spacing %s, counter %.2f frames/s" % (u, su.stats(sp), rate))
    res.append(("M3", "; ".join(m3) or "no dumps", {}))
    return res


def node_means(rows):
    m1 = [su.hb(f) for _, f, c in dumps(rows) if f[1] == "1" and f[6] == "270" and c is not None and int(c[3]) - 1 >= 5]
    if not m1:
        return None, 0
    return [statistics.fmean(b[i] for b in m1) for i in range(104)], len(m1)


def end_comp(rows):
    s4 = [f for f in rows if f[0] == "P" and f[1] == "4" and whole(f) and f[6] == "152"]
    return [x & 0x3F for x in su.hb(s4[-1])[:104]] if s4 else None


def combine(per):
    decided = [(u, o) for u, o in per if o != "not measured"]
    if not decided:
        return "not measured"
    out = "miss" if any(o == "miss" for _, o in decided) else "hit"
    skipped = [u for u, o in per if o == "not measured"]
    if skipped:
        out += " (decided on %s; %s not measured)" % (", ".join(u for u, _ in decided), ", ".join(skipped))
    return out


def r2_v5_item(means, n, comp, d):
    a, modal, step = d["R2 node offsets"]["a"], d["R2 modal codes"]["comp"], d["R2 comp step"]["delta"]
    s1a = su.share([156 <= m <= 201 for m in means])
    s1c = su.share([175 <= m <= 205 for m in means])
    o1a = ("%d dumps, share 156..201 %.3f (means %.1f..%.1f)" % (n, s1a, min(means), max(means)),
           "hit" if s1a >= 0.98 else "miss")
    o1c = ("%d dumps, share 175..205 %.3f" % (n, s1c), "hit" if 0.45 <= s1c <= 0.85 else "miss")
    if comp is None:
        return o1a, ("no end snapshot", "not measured"), o1c
    r = [means[i] - (a[i] + step * comp[i]) for i in range(104)]
    tol, lead = 4, ""
    if "R2 common mode" in d:
        c = statistics.median(r)
        r = [x - c for x in r]
        tol, lead = d["R2 common mode"]["tolerance"], "c %+.2f; " % c
    s = su.share([abs(x) <= tol for x in r])
    off = [i for i in range(104) if comp[i] != modal[i]]
    if off:
        worst = max(abs(r[i]) for i in off)
        clause = "%d nodes off the modal code, max |r| %.2f" % (len(off), worst)
        ok = s >= 0.95 and worst <= tol
    else:
        clause = "0 nodes off the modal code (clause not measured)"
        ok = s >= 0.95
    return o1a, ("%sshare |r|<=%g %.3f, max |r| %.2f; %s" % (lead, tol, s, max(abs(x) for x in r), clause),
                 "hit" if ok else "miss"), o1c


def r2_v5_entries(runs, signal, ids):
    per = {e: [] for e in ids}
    for u in RUNS:
        if u not in runs:
            outs = [("no item", "not measured")] * 3
        else:
            means, n = node_means(runs[u]["rows"])
            if means is None:
                outs = [("no mode-1 dumps with a counter and frame>=5", "not measured")] * 3
            else:
                outs = r2_v5_item(means, n, end_comp(runs[u]["rows"]), signal["definitions"])
        for e, o in zip(ids, outs):
            per[e].append((u, o))
    return [(e, "; ".join("%s %s: %s" % (u, m, o) for u, (m, o) in per[e]),
             combine([(u, o) for u, (_, o) in per[e]])) for e in ids]


def signal_entries(runs, signal):
    v5 = any(x["id"] == "P-R2-1a" for x in signal["entries"])
    ids = R2_V6_IDS if any(x["id"] == "P-R2-1d" for x in signal["entries"]) else R2_V5_IDS
    d270 = [(f, c) for u in RUNS if u in runs for _, f, c in dumps(runs[u]["rows"]) if f[6] == "270"]
    res = su.r2_entries(d270) if d270 else [(i, "no 270-byte dumps", "not measured") for i in R2_IDS]
    if v5:
        res = r2_v5_entries(runs, signal, ids) + [x for x in res if x[0] != "P-R2-1"]
    other = [x["id"] for x in signal["entries"] if x["id"] not in R2_IDS + (ids if v5 else ())]
    res.append((" ".join(other), "not measured (data not in batch I)", ""))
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

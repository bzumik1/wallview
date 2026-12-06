import argparse
import json
import os
import re
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_pilot as cp
import score_batch_i as si
import score_batch_u as su

PROBES = {"A": 5, "B": 5, "C": 6, "D0": 2, "D": 3, "E": 3}
REQUIRED = ("A", "B", "C", "D0", "D")
NAME = re.compile(r"^C(A|B|C|D0|D|E)-\d{4}$")
COLS = 8


def batch_times(run):
    out, at = [], None
    for raw in open(os.path.join(run, "batch")).read().splitlines():
        words = raw.split()
        if not words:
            continue
        if words[0] == "at":
            at = int(words[1])
            words = words[2:]
        if words[0] == "record":
            out.append(at)
    return out


def snaps(run):
    out = {}
    for f in cp.lines_of(os.path.join(run, "seg", "snaps.log")) or []:
        if f[0] != "snap" or "zones:" not in f:
            continue
        cut = f.index("zones:")
        s = dict(x.split("=", 1) for x in f[2:cut] if "=" in x)
        s["zones"] = {}
        for z in f[cut + 1:]:
            m = re.match(r"^([^=]+)=(-?\d+)$", z)
            if m:
                s["zones"][m.group(1)] = int(m.group(2))
        out[f[1]] = s
    return out


def load_stops(run):
    stops, never = [], False
    for f in cp.lines_of(os.path.join(run, "seg", "seg.log")) or []:
        text = " ".join(f[1:])
        if text.startswith("load stopped:"):
            stops.append(int(f[0]))
        if text.startswith("load not started:"):
            never = True
    return stops, never


def probe(run, n, at, signal):
    rows = cp.lines_of(os.path.join(run, "out", "%d-%d.txt" % (n, cp.last_try(run, n))))
    p = {"c": None, "why": "record missing", "t": at}
    if rows is None:
        return p
    start = next((f for f in rows if f[0] == "T" and len(f) > 3 and f[3] == "start"), None)
    if start is not None:
        p["t"] = int(start[2]) / 1e9
    end = next((i for i, f in enumerate(rows) if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)
    if end is None:
        p["why"] = "no end line"
        return p
    p["end"] = int(rows[end][2]) / 1e9
    touch = dict(x.split("=", 1) for x in rows[end][6:] if "=" in x).get("touch")
    if touch not in (None, "0"):
        p["why"] = "touch detected (%s)" % touch
        return p
    rows = rows[: end + 1]
    means, count = si.node_means(rows)
    if means is None:
        p["why"] = "no mode-1 dumps with a counter and frame>=5"
        return p
    comp = si.end_comp(rows)
    if comp is None:
        p["why"] = "no end snapshot"
        return p
    d = signal["definitions"]
    a, step = d["R2 node offsets"]["a"], d["R2 comp step"]["delta"]
    r = [means[i] - (a[i] + step * comp[i]) for i in range(104)]
    c = statistics.median(r)
    res = [x - c for x in r]
    p.update(c=c, why="", means=means, count=count, comp=comp, res=res,
             row0=statistics.fmean(res[:COLS]) - statistics.fmean(res[COLS:]))
    return p


def load_run(run, signal):
    its = cp.items(run)
    nums = [n for n, it in enumerate(its, 1) if it[0] == "record" and it[1] in ("1", "15")]
    times = batch_times(run)
    stops, never = load_stops(run)
    return {"probes": [probe(run, n, times[k] if k < len(times) else None, signal) for k, n in enumerate(nums)],
            "snaps": snaps(run), "stops": stops, "never": never}


def parse_runs(args, signal):
    out = {}
    for a in args:
        seg, sep, path = a.partition("=")
        if not sep or seg not in PROBES:
            path = a
            m = NAME.match(os.path.basename(os.path.normpath(a)))
            if not m:
                sys.exit("cannot tell the segment of %s: use SEG=path" % a)
            seg = m.group(1)
        if seg in out:
            sys.exit("more than one run for segment %s" % seg)
        out[seg] = load_run(path, signal)
    return out


def probes(runs):
    for seg in PROBES:
        if seg in runs:
            for k, p in enumerate(runs[seg]["probes"], 1):
                yield seg, k, p


def c_of(runs, seg, k):
    if seg not in runs or len(runs[seg]["probes"]) < k:
        return None
    return runs[seg]["probes"][k - 1]["c"]


def every_probe(outs, expected):
    decided = [o for o in outs if o != "not measured"]
    if "miss" in decided:
        return "miss"
    if not decided:
        return "not measured"
    if len(decided) < expected:
        return "hit (decided on %d of %d probes)" % (len(decided), expected)
    return "hit"


def row0_only(p, tol):
    bad = [i for i in range(104) if abs(p["res"][i]) > tol]
    return "%d nodes beyond %g, %d of them in row 0%s" % (
        len(bad), tol, sum(i < COLS for i in bad), ", row-0 only" if bad and all(i < COLS for i in bad) else "")


def per_probe(runs, signal):
    d = signal["definitions"]
    tol = d["R2 common mode"]["tolerance"]
    expected = sum(PROBES[s] for s in PROBES if s in REQUIRED or s in runs)
    lines, c1, c2, why1 = [], [], [], []
    for seg, k, p in probes(runs):
        name = "%s probe %d" % (seg, k)
        if p["c"] is None:
            c1.append("not measured")
            c2.append("not measured")
            lines.append((name, p["why"], "not measured"))
            continue
        a, dd, c = si.r2_v5_item(p["means"], p["count"], p["comp"], d)
        c1.append(dd[1])
        c2.append("miss" if "miss" in (a[1], c[1]) else a[1])
        lines.append((name, "c %+.2f, row-0 excess %+.2f; 1d %s (%s); 1a %s (%s); 1c %s (%s)" % (
            p["c"], p["row0"], dd[1], dd[0], a[1], a[0], c[1], c[0]), "reported"))
        if dd[1] == "miss":
            why1.append("%s: %s" % (name, row0_only(p, tol)))
    missing = [s for s in REQUIRED if s not in runs]
    note = "; segments without a run: %s" % " ".join(missing) if missing else ""
    count = lambda o: "%d hit, %d miss, %d not measured of %d expected probes" % (
        o.count("hit"), o.count("miss"), expected - o.count("hit") - o.count("miss"), expected)
    lines.append(("C-1", count(c1) + note + "".join("; " + w for w in why1), every_probe(c1, expected)))
    lines.append(("C-2", count(c2) + note, every_probe(c2, expected)))
    return lines


def drift(runs, params):
    cs = [c_of(runs, "A", k) for k in range(1, PROBES["A"] + 1)]
    have = [x for x in cs if x is not None]
    lines = []
    if not have:
        o3 = "not measured"
        m3 = "no A probe with c"
    else:
        span = max(have) - min(have)
        o3 = "miss" if span > params["a_range_max"] else ("hit" if len(have) == len(cs) else "not measured")
        m3 = "c %s, max - min %.2f" % (" ".join("none" if x is None else "%+.2f" % x for x in cs), span)
    lines.append(("C-3", m3, o3))
    steps = [abs(b - a) for a, b in zip(cs, cs[1:]) if a is not None and b is not None]
    if any(s > params["a_step_max"] for s in steps):
        o4 = "miss"
    else:
        o4 = "hit" if len(steps) == len(cs) - 1 else "not measured"
    lines.append(("C-4", "%d pairs, steps %s" % (len(steps), " ".join("%.2f" % s for s in steps) or "none"), o4))
    slope = None
    if len(have) >= params["a_slope_min_probes"]:
        ps = [p for p in runs["A"]["probes"] if p["c"] is not None]
        tm = statistics.fmean(p["t"] for p in ps)
        cm = statistics.fmean(p["c"] for p in ps)
        den = sum((p["t"] - tm) ** 2 for p in ps)
        if den > 0:
            slope = sum((p["t"] - tm) * (p["c"] - cm) for p in ps) / den
    lines.append(("A slope", "none" if slope is None else "%+.3f counts per 1000 s" % (slope * 1000), "reported"))
    return lines, slope, o4


def pearson(xs, ys):
    xm, ym = statistics.fmean(xs), statistics.fmean(ys)
    den = (sum((x - xm) ** 2 for x in xs) * sum((y - ym) ** 2 for y in ys)) ** 0.5
    return None if den == 0 else sum((x - xm) * (y - ym) for x, y in zip(xs, ys)) / den


def row0_entries(runs, params):
    have = [(seg, k, p) for seg, k, p in probes(runs) if p["c"] is not None]
    r = pearson([p["c"] for _, _, p in have], [p["row0"] for _, _, p in have]) if len(have) > 2 else None
    m5 = "%d probes, Pearson of row-0 excess with c %s" % (len(have), "none" if r is None else "%.2f" % r)
    high = [(seg, k, p) for seg, k, p in have if p["c"] > params["row0_c_above"]]
    m6 = "; ".join("%s probe %d c %+.2f excess %+.2f" % (s, k, p["c"], p["row0"]) for s, k, p in high)
    o6 = "not measured" if not high else (
        "hit" if all(p["row0"] > params["row0_excess_above"] for _, _, p in high) else "miss")
    return [("C-5", m5, "reported"), ("C-6", m6 or "no probe with c > %g" % params["row0_c_above"], o6)]


def zone_mean(snap_list, zone):
    return statistics.fmean(s["zones"][zone] for s in snap_list if zone in s["zones"])


def rule_t(runs, slope, params):
    nm = lambda why: (why, "not measured")
    if "C" not in runs:
        return nm("no C run")
    if slope is None:
        return nm("no A slope")
    run = runs["C"]
    need = (1, 2, 3, 4, 6)
    lost = [k for k in need if c_of(runs, "C", k) is None]
    if lost:
        return nm("no c in C probes %s" % " ".join(map(str, lost)))
    ps = {k: run["probes"][k - 1] for k in need}
    if run["never"] or "load-start" not in run["snaps"]:
        return nm("the load did not start")
    if any(s < ps[4]["end"] for s in run["stops"]):
        return nm("the load was stopped before the S+450 probe ended")
    base = [run["snaps"].get("probe1-%s" % x) for x in ("pre", "post")]
    loaded = [run["snaps"].get("probe%d-%s" % (k, x)) for k in (2, 3, 4) for x in ("pre", "post")]
    loaded = [s for s in loaded if s]
    if not base[0] or not loaded:
        return nm("thermal snaps missing")
    zones = [z for z in base[0]["zones"] if any(z in s["zones"] for s in loaded)]
    if not zones:
        return nm("no thermal zone in the snaps")
    hottest = max(zones, key=lambda z: max(s["zones"].get(z, -10 ** 9) for s in loaded))
    rise = (max(s["zones"].get(hottest, -10 ** 9) for s in loaded) - base[0]["zones"][hottest]) / 1000
    if rise < params["t_min_rise_c"]:
        return nm("hottest zone %s rose only %.1f C" % (hottest, rise))
    mean_t = (ps[3]["t"] + ps[4]["t"]) / 2
    mean_c = (ps[3]["c"] + ps[4]["c"]) / 2
    corr = slope * (mean_t - ps[1]["t"])
    delta = mean_c - ps[1]["c"] - corr
    sign = 1 if delta >= 0 else -1
    same = all(sign * (ps[k]["c"] - ps[1]["c"] - slope * (ps[k]["t"] - ps[1]["t"])) > 0 for k in (2, 3, 4))
    back = sign * (mean_c - (ps[6]["c"] - slope * (ps[6]["t"] - mean_t)))
    big = abs(delta) >= params["t_min_delta"] and abs(delta) >= params["t_drift_factor"] * abs(corr)
    ok = big and same and back >= params["t_return_share"] * abs(delta)
    warm = [s for k in (3, 4) for s in (run["snaps"].get("probe%d-%s" % (k, x)) for x in ("pre", "post")) if s]
    dt = (zone_mean(warm, hottest) - zone_mean([s for s in base if s], hottest)) / 1000 if warm else 0
    return ("delta %+.2f (drift term %+.2f), same side %s, return %+.2f; %s rise %.1f C, dc/dT %s per C" % (
        delta, corr, "yes" if same else "no", back, hottest, rise, "none" if not dt else "%+.3f" % (delta / dt)),
        "supported" if ok else "not supported")


def rule_d(runs, params):
    if "B" not in runs:
        return "no B run", "not measured"
    run = runs["B"]

    def valid(k):
        if c_of(runs, "B", k) is None:
            return "probe %d has no c" % k
        want = "0" if k % 2 else "4"
        for x in ("pre", "post"):
            s = run["snaps"].get("probe%d-%s" % (k, x))
            if s is None or s.get("bl_power") != want:
                return "probe %d %s snap bl_power %s, want %s" % (k, x, s.get("bl_power") if s else "missing", want)
        return None

    diffs, whys = [], []
    for k in (2, 4):
        bad = [w for w in map(valid, (k - 1, k, k + 1)) if w]
        if bad:
            whys.append("off probe %d not measured: %s" % (k, "; ".join(bad)))
            continue
        d = c_of(runs, "B", k) - (c_of(runs, "B", k - 1) + c_of(runs, "B", k + 1)) / 2
        diffs.append(d)
        whys.append("off probe %d difference %+.2f" % (k, d))
    if len(diffs) < 2:
        return "; ".join(whys), "not measured"
    ok = diffs[0] * diffs[1] > 0 and all(abs(d) >= params["d_min_diff"] for d in diffs)
    return "; ".join(whys), "supported" if ok else "not supported"


def boot_step(runs, seg, before, slope, params):
    if c_of(runs, seg, 1) is None:
        return "%s: no c in its first probe" % seg, "not measured"
    if before is None or before["c"] is None:
        return "%s: no c in the last probe before it" % seg, "not measured"
    after = runs[seg]["probes"][0]
    gap = after["t"] - before["t"]
    s = runs[seg]["snaps"].get("probe1-pre")
    if s is None or not s.get("up", "").isdigit() or int(s["up"]) >= gap:
        return "%s: no proof of a boot between the two probes" % seg, "not measured"
    delta = after["c"] - before["c"]
    thr = params["b_min_step"] + params["b_drift_factor"] * abs(slope) * gap
    return ("%s: step %+.2f over %.0f s, threshold %.2f" % (seg, delta, gap, thr),
            "supported" if abs(delta) >= thr else "not supported")


def rule_b(runs, slope, o4, params):
    if slope is None or o4 != "hit":
        return "C-4 is '%s' or there is no A slope" % o4, "not measured"
    res = []
    if "D" in runs:
        before = runs["D0"]["probes"][-1] if "D0" in runs and len(runs["D0"]["probes"]) == PROBES["D0"] else None
        res.append(("D", boot_step(runs, "D", before, slope, params)))
    if "E" in runs and runs["E"]["probes"]:
        t = runs["E"]["probes"][0]["t"]
        earlier = [p for seg, _, p in probes(runs) if seg != "E" and p["t"] is not None and t is not None and p["t"] < t]
        before = max(earlier, key=lambda p: p["t"]) if earlier else None
        res.append(("E", boot_step(runs, "E", before, slope, params)))
    if not res:
        return "no D run", "not measured"
    meas = "; ".join(m for _, (m, _) in res)
    outs = dict((seg, o) for seg, (_, o) in res)
    if "supported" in outs.values():
        return meas, "supported"
    return meas, "not supported" if outs.get("D") == "not supported" else "not measured"


def score(runs, signal, rules):
    params = rules["parameters"]
    lines = per_probe(runs, signal)
    more, slope, o4 = drift(runs, params)
    lines += more + row0_entries(runs, params)
    t = rule_t(runs, slope, params)
    d = rule_d(runs, params)
    b = rule_b(runs, slope, o4, params)
    lines += [("D-T",) + t, ("D-D",) + d, ("D-B",) + b]
    outs = {"D-T": t[1], "D-D": d[1], "D-B": b[1]}
    held = [k for k, v in outs.items() if v == "supported"]
    unmeasured = [k for k, v in outs.items() if v == "not measured"]
    if held:
        lines.append(("D-none", "supported rules: %s" % " ".join(held), "not supported"))
    elif unmeasured:
        lines.append(("D-none", "not measured: %s" % " ".join(unmeasured), "inconclusive"))
    else:
        lines.append(("D-none", "all three measured, none supported", "supported"))
    return lines


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run", nargs="+")
    ap.add_argument("--signal", required=True)
    ap.add_argument("--rules", required=True)
    a = ap.parse_args()
    with open(a.signal) as fh:
        signal = json.load(fh)
    with open(a.rules) as fh:
        rules = json.load(fh)
    for line in score(parse_runs(a.run, signal), signal, rules):
        print("%s | %s | %s" % line)


if __name__ == "__main__":
    main()

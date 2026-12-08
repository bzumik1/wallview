import argparse
import json
import math
import os
import re
import statistics

import score_batch_f as sbf

TARGETS = {"T1": (210, 203), "T2": (240, 203), "T3": (210, 222), "T4": (240, 222), "T5": (450, 203)}
PATHS = {"A": ((150, 203), (330, 203)), "B": ((240, 100), (240, 380)), "C": ((180, 185), (300, 295))}
TOUCH_D = 37
STYLUS_D = 6
PRESSED = 3
GAP0 = 0.2
EPISODE_SPLIT = 1.0
HOLD_TARGETS = ("T1", "T2", "T3", "T4", "T5")

ITEMS = {
    "F02": dict(tool="finger", mode="0", lead=3.0, taps=10, every=1.2, act="dtap", cluster_gap=0.45),
    "F04": dict(tool="finger light", mode="15", lead=3.0, holds=HOLD_TARGETS, on=10.0, off=3.0),
    "F05": dict(tool="finger light", mode="0", lead=3.0, holds=HOLD_TARGETS, on=10.0, off=3.0),
    "F06": dict(tool="finger firm", mode="0", lead=3.0, holds=HOLD_TARGETS, on=10.0, off=3.0),
    "F07": dict(tool="finger firm", mode="15", lead=3.0, holds=HOLD_TARGETS, on=10.0, off=3.0),
    "F09": dict(tool="finger", mode="15", lead=3.0, drags=("A", "B", "C"), drag_on=15.0, off=3.0),
    "S1": dict(tool="rubber", mode="15", lead=3.0, holds=HOLD_TARGETS, on=6.0, off=2.0, drags=("A",), drag_on=12.0),
    "S2": dict(tool="rubber", mode="0", lead=3.0, taps=5, every=1.2, act="tap", cluster_gap=0.25,
               holds=HOLD_TARGETS, on=4.0, off=1.5, drags=("A",), drag_on=10.0),
    "S3": dict(tool="disc", mode="15", lead=3.0, holds=HOLD_TARGETS, on=6.0, off=2.0, drags=("A",), drag_on=12.0),
    "S4": dict(tool="disc", mode="0", lead=3.0, taps=5, every=1.2, act="tap", cluster_gap=0.25,
               holds=HOLD_TARGETS, on=4.0, off=1.5, drags=("A",), drag_on=10.0),
}
ORDER = ("F04", "F07", "S1", "S3", "F05", "F06", "S2", "S4", "F09", "F02")
POOL_TOOLS = ("rubber", "disc", "finger light", "finger firm")
CLASSES = (("node centre T1,T5", ("T1", "T5")), ("row boundary T3", ("T3",)), ("column boundary T2,T4", ("T2", "T4")))


def phase(act, t0, t1, gap, **kw):
    d = {"act": act, "t0": t0, "t1": t1, "gap": gap}
    d.update(kw)
    return d


def build_phases(spec):
    t = spec["lead"]
    out = []
    off = spec.get("off", 0.0)
    for i in range(spec.get("taps", 0)):
        out.append(phase(spec["act"], t, t + spec["every"], 0.0, target="T1", index=i + 1))
        t += spec["every"]
    if spec.get("taps") and spec.get("holds"):
        t += off
    holds = spec.get("holds", ())
    for i, tg in enumerate(holds):
        out.append(phase("hold", t, t + spec["on"], off, target=tg))
        t += spec["on"] + (off if i < len(holds) - 1 else 0.0)
    if holds and spec.get("drags"):
        t += off
    drags = spec.get("drags", ())
    for i, pa in enumerate(drags):
        out.append(phase("drag", t, t + spec["drag_on"], off, path=pa))
        t += spec["drag_on"] + (off if i < len(drags) - 1 else 0.0)
    return out


def inner(ph):
    return ph["t0"] + sbf.EDGE_IN, ph["t1"] - sbf.EDGE_OUT


def in_win(t, w):
    return w[0] <= t <= w[1]


def med(xs):
    xs = list(xs)
    return statistics.median(xs) if xs else None


def quant(xs, q):
    xs = sorted(xs)
    if not xs:
        return None
    k = (len(xs) - 1) * q
    lo = int(math.floor(k))
    hi = min(lo + 1, len(xs) - 1)
    return xs[lo] + (xs[hi] - xs[lo]) * (k - lo)


def fmt(x, nd=1):
    if x is None:
        return "-"
    return "%.*f" % (nd, x)


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def med_xy(pts):
    return (statistics.median(p[0] for p in pts), statistics.median(p[1] for p in pts))


def rms_about_median(pts):
    if len(pts) < 2:
        return None
    m = med_xy(pts)
    return math.sqrt(statistics.fmean(dist(p, m) ** 2 for p in pts))


def decode_read(hexs):
    b = bytes.fromhex(hexs)
    if len(b) < 7:
        return None
    count = b[5] & 0x7F
    pressed = count > 0 and ((b[0] & 0x0F) >> 1) == PRESSED
    x = (b[1] << 4) | (b[3] >> 4)
    y = (b[2] << 4) | (b[3] & 0x0F)
    return {"count": count, "pressed": pressed, "x": x, "y": y}


def load_reads(path):
    t0, out = None, []
    with open(path, errors="replace") as fh:
        for line in fh:
            f = line.split()
            if not f:
                continue
            if f[0] == "T" and len(f) > 3 and f[3] == "start":
                t0 = int(f[1])
            elif f[0] == "T" and len(f) > 3 and f[3] == "end":
                break
            elif t0 is not None and f[0] == "D" and len(f) >= 4:
                r = decode_read(f[3])
                if r is not None:
                    r["t"] = (int(f[1]) - t0) / 1e9
                    out.append(r)
    return out


def idle_reference(d1, d5, phases, spec):
    lead = [v for t, v in d1 if t < spec["lead"] - sbf.LEAD_TOL and sbf.quiet(d5, t)]
    src = "lead"
    if len(lead) < sbf.MIN_IDLE:
        gaps = [(p["t1"] + sbf.LIFT_SETTLE, p["t1"] + p["gap"] - sbf.LEAD_TOL) for p in phases if p["act"] in ("hold", "drag")]
        gaps = [g for g in gaps if g[1] > g[0]]
        lead += [v for t, v in d1 if any(g[0] <= t <= g[1] for g in gaps) and sbf.quiet(d5, t)]
        src = "lead and off gaps"
    if len(lead) < sbf.MIN_IDLE:
        return None, "%d quiet mode-1 dumps" % len(lead)
    ref = [statistics.fmean(v[i] for v in lead) for i in range(104)]
    return ref, "%s, %d dumps" % (src, len(lead))


def idle_noise(d1, d5, spec):
    quiet5 = [max(abs(x) for x in v) for t, v in d5 if t < spec["lead"] - sbf.LEAD_TOL]
    lead1 = [v for t, v in d1 if t < spec["lead"] - sbf.LEAD_TOL]
    sd = [statistics.pstdev(v[i] for v in lead1) for i in range(104)] if len(lead1) >= sbf.MIN_IDLE else []
    return med(quiet5), (max(quiet5) if quiet5 else None), med(sd), (max(sd) if sd else None)


def runs_below(flags, dt):
    runs, cur = [], 0
    for ok in flags:
        if ok:
            if cur:
                runs.append(cur)
            cur = 0
        else:
            cur += 1
    if cur:
        runs.append(cur)
    return len(runs), (max(runs) if runs else 0), (max(runs) * dt if runs else 0.0)


def contact_episodes(times):
    eps = []
    for t in sorted(times):
        if eps and t - eps[-1][1] <= EPISODE_SPLIT:
            eps[-1][1] = t
        else:
            eps.append([t, t])
    return eps


def lags(times, ph):
    best, size = None, 0.0
    for a, b in contact_episodes(times):
        ov = min(b, ph["t1"]) - max(a, ph["t0"])
        if ov > size:
            best, size = (a, b), ov
    if best is None:
        return None, None
    return best[0] - ph["t0"], best[1] - ph["t1"]


def project(pts, path):
    (ax, ay), (bx, by) = path
    length = math.hypot(bx - ax, by - ay)
    ux, uy = (bx - ax) / length, (by - ay) / length
    proj = [((x - ax) * ux + (y - ay) * uy) / length for x, y in pts]
    off = [abs(-(x - ax) * uy + (y - ay) * ux) for x, y in pts]
    return proj, off


def snap_share(pts):
    near = [abs(x - (int(x // sbf.COL_PITCH) + 0.5) * sbf.COL_PITCH) <= sbf.COL_CENTRE for x, _ in pts]
    return sum(near) / len(near) if near else None


def detections5(d5):
    return [t for t, v in d5 if max(abs(x) for x in v) >= sbf.PRESENT_D]


def hold5(d1, d5, ref, ph, dt):
    w = inner(ph)
    dd = [(t, v) for t, v in d5 if in_win(t, w)]
    out = {"n": len(dd)}
    if not dd:
        return out
    peaks = [max(abs(x) for x in v) for _, v in dd]
    out["peak"] = statistics.median(peaks)
    out["peak_q1"], out["peak_q3"] = quant(peaks, 0.25), quant(peaks, 0.75)
    for key, thr in (("det6", STYLUS_D), ("det12", sbf.PRESENT_D), ("det37", TOUCH_D)):
        out[key] = sum(1 for p in peaks if p >= thr) / len(peaks)
    out["nodes12"] = statistics.median(sum(1 for x in v if abs(x) >= sbf.PRESENT_D) for _, v in dd)
    out["nodes_half"] = statistics.median(sum(1 for x in v if abs(x) >= max(STYLUS_D, 0.5 * p)) for (_, v), p in zip(dd, peaks))
    mean_abs = [statistics.fmean(abs(v[i]) for _, v in dd) for i in range(104)]
    pk_node = max(range(104), key=lambda i: mean_abs[i])
    out["peak_node"] = pk_node
    w1 = [v for t, v in d1 if in_win(t, w)]
    if ref is not None and w1:
        out["raw"] = abs(statistics.fmean(v[pk_node] for v in w1) - ref[pk_node])
    cs = [c for c in (sbf.centroid(v) for _, v in dd) if c is not None]
    tg = TARGETS[ph["target"]]
    if cs:
        m = med_xy(cs)
        out["cent_err"] = dist(m, tg)
        out["cent_med"] = m
        out["scatter"] = rms_about_median(cs)
    out["runs"], out["longest"], out["longest_s"] = runs_below([p >= sbf.PRESENT_D for p in peaks], dt)
    det = detections5(d5)
    out["first"], out["last"] = lags(det, ph)
    if out["first"] is not None:
        span = [p for t, v in d5 if ph["t0"] + out["first"] <= t <= ph["t1"] + out["last"] for p in [max(abs(x) for x in v)]]
        out["span_det12"] = sum(1 for p in span if p >= sbf.PRESENT_D) / len(span)
    return out


def drag5(d5, ph, dt):
    w = inner(ph)
    dd = [(t, v) for t, v in d5 if in_win(t, w)]
    out = {"n": len(dd)}
    if not dd:
        return out
    peaks = [max(abs(x) for x in v) for _, v in dd]
    out["peak"] = statistics.median(peaks)
    out["det12"] = sum(1 for p in peaks if p >= sbf.PRESENT_D) / len(peaks)
    out["det37"] = sum(1 for p in peaks if p >= TOUCH_D) / len(peaks)
    cs = [c for c in (sbf.centroid(v) for _, v in dd) if c is not None]
    if cs:
        proj, off = project(cs, PATHS[ph["path"]])
        out["span"] = max(proj) - min(proj)
        out["span90"] = quant(proj, 0.95) - quant(proj, 0.05)
        out["off_med"], out["off_p90"] = statistics.median(off), quant(off, 0.9)
        out["snap"] = snap_share(cs)
    out["runs"], out["longest"], out["longest_s"] = runs_below([p >= sbf.PRESENT_D for p in peaks], dt)
    out["first"], out["last"] = lags(detections5(d5), ph)
    return out


def coverage(ts, w):
    ts = sorted(t for t in ts if in_win(t, w))
    if not ts:
        return 0.0
    return sum(min(b - a, GAP0) for a, b in zip(ts, ts[1:])) / max(w[1] - w[0], 1e-9)


def episodes(rs):
    eps, cur = [], []
    for r in rs:
        if r["pressed"]:
            cur.append(r)
        elif cur:
            eps.append(cur)
            cur = []
    if cur:
        eps.append(cur)
    return eps


def window_reads0(reads, ph):
    w = inner(ph)
    rs = [r for r in reads if in_win(r["t"], w)]
    pr = [r for r in rs if r["pressed"]]
    out = {"reads": len(rs), "pressed": len(pr), "rate": len(rs) / (w[1] - w[0])}
    out["cov"] = coverage([r["t"] for r in pr], w)
    if rs:
        out["pressed_share"] = len(pr) / len(rs)
    eps = episodes(rs)
    out["episodes"] = len(eps)
    out["releases"] = sum(1 for r in rs if r["count"] == 0)
    gaps = [b[0]["t"] - a[-1]["t"] for a, b in zip(eps, eps[1:])]
    out["longest_gap"] = max(gaps) if gaps else 0.0
    out["gaps02"] = sum(1 for a, b in zip(pr, pr[1:]) if b["t"] - a["t"] > GAP0)
    if out["cov"] > 0:
        out["pressed_rate"] = len(pr) / (out["cov"] * (w[1] - w[0]))
    pt = [r["t"] for r in reads if r["pressed"]]
    out["first"], out["last"] = lags(pt, ph)
    if out["first"] is not None:
        out["span_cov"] = coverage(pt, (ph["t0"] + out["first"], ph["t1"] + out["last"]))
    return out, [(r["x"], r["y"]) for r in pr]


def hold0(reads, ph):
    out, xy = window_reads0(reads, ph)
    if xy:
        m = med_xy(xy)
        out["cent_err"] = dist(m, TARGETS[ph["target"]])
        out["cent_med"] = m
        out["scatter"] = rms_about_median(xy)
    return out


def drag0(reads, ph):
    out, xy = window_reads0(reads, ph)
    if xy:
        proj, off = project(xy, PATHS[ph["path"]])
        out["span"] = max(proj) - min(proj)
        out["span90"] = quant(proj, 0.95) - quant(proj, 0.05)
        out["off_med"], out["off_p90"] = statistics.median(off), quant(off, 0.9)
    return out


def taps0(reads, phases, spec):
    taps = [p for p in phases if p["act"] in ("tap", "dtap")]
    w = (taps[0]["t0"], taps[-1]["t1"] + 1.0)
    pr = [r for r in reads if r["pressed"] and in_win(r["t"], w)]
    cl = []
    for r in pr:
        if cl and r["t"] - cl[-1][-1]["t"] <= spec["cluster_gap"]:
            cl[-1].append(r)
        else:
            cl.append([r])
    return taps, cl


def lead_touched(reads, d5, spec):
    if spec["mode"] == "0":
        return sum(1 for r in reads if r["pressed"] and r["t"] < spec["lead"])
    return sum(1 for t, v in d5 if t < spec["lead"] and max(abs(x) for x in v) >= sbf.PRESENT_D)


def parse_summary(batch):
    accepted = {}
    with open(os.path.join(batch, "summary.txt")) as fh:
        for line in fh:
            f = line.split()
            if len(f) < 3 or f[0] not in ITEMS:
                continue
            runs = [x for x in f[2:] if re.fullmatch(r"[A-Z]\d+-\d{6}", x)]
            if runs:
                accepted[f[0]] = (runs[-1], len(runs))
    return accepted


def guide_gap(run_dir):
    try:
        with open(os.path.join(run_dir, "check.json")) as fh:
            return json.load(fh).get("metrics", {}).get("guide_gap_s")
    except (OSError, ValueError):
        return None


class Run:
    def __init__(self, item, run, run_dir, tries):
        self.item, self.run, self.tries = item, run, tries
        self.spec = ITEMS[item]
        self.phases = build_phases(self.spec)
        self.gap = guide_gap(run_dir)
        path = os.path.join(run_dir, "out", "1-1.txt")
        rec = sbf.record(path)
        self.d1 = [(t, v) for m, t, v in rec if m == "1"]
        self.d5 = [(t, v) for m, t, v in rec if m == "5"]
        self.reads = load_reads(path)
        times = [b - a for (a, _), (b, _) in zip(self.d5, self.d5[1:])]
        self.dt = med(times) or 0.115
        self.ref, self.ref_why = idle_reference(self.d1, self.d5, self.phases, self.spec) if self.d5 else (None, "no mode-5 dumps")
        self.rows = {}

    def of(self, act):
        return [p for p in self.phases if p["act"] == act]

    def compute(self):
        if self.spec["mode"] == "15":
            self.rows["hold"] = [(p, hold5(self.d1, self.d5, self.ref, p, self.dt)) for p in self.of("hold")]
            self.rows["drag"] = [(p, drag5(self.d5, p, self.dt)) for p in self.of("drag")]
        else:
            self.rows["hold"] = [(p, hold0(self.reads, p)) for p in self.of("hold")]
            self.rows["drag"] = [(p, drag0(self.reads, p)) for p in self.of("drag")]


def show_runs(runs, out):
    out.append("== runs")
    out.append("item tool          mode  tries  guide_gap_s  dumps5 dumps1 reads  lead_touch  idle reference; idle noise (mode-5 max |v| median/max; mode-1 node std median/max)")
    for r in runs:
        n5 = idle_noise(r.d1, r.d5, r.spec) if r.d5 else (None,) * 4
        out.append("%-4s %-13s %-5s %-6d %-12s %-6d %-6d %-6d %-11d %s; %s/%s; %s/%s" % (
            r.item, r.spec["tool"], r.spec["mode"], r.tries, fmt(r.gap, 3), len(r.d5), len(r.d1), len(r.reads),
            lead_touched(r.reads, r.d5, r.spec), r.ref_why, fmt(n5[0]), fmt(n5[1]), fmt(n5[2], 2), fmt(n5[3], 2)))


def show_holds5(runs, out):
    out.append("")
    out.append("== holds, modes 1/5 (inner window: 1.8 s after planned start to 0.2 s before planned end)")
    out.append("peak = median over dumps of the largest |mode-5 value|, q1-q3 beside it; det6/12/37 = share of dumps with peak >= 6/12/37;")
    out.append("raw = |mean mode-1 minus idle reference| at the node with the largest mean |mode-5|; nodes12/half = nodes >= 12 / >= half the peak;")
    out.append("err = distance of the median mode-5 centroid (peak >= 12) from the target, scat = radial rms of the centroids about their median;")
    out.append("runs/long = runs of dumps below 12 and the longest (dumps, s); first/last = start of the contact episode that overlaps the planned hold most, relative to the planned start (negative = early),")
    out.append("and its end minus the planned end (positive = later); an episode is a run of detections with no gap above 1 s (a descriptive choice, not derived from the data; episodes of adjacent holds merge when the pause is shorter, which shows as a negative first); sp12 = share of dumps at >= 12 between its start and end")
    out.append("item hold tgt  n   peak   q1-q3     det6  det12 det37  raw   node  nodes12 half  err   scat  runs long  long_s first  last  sp12")
    for r in [r for r in runs if r.spec["mode"] == "15"]:
        for k, (p, m) in enumerate(r.rows.get("hold", []), 1):
            if not m.get("n"):
                out.append("%-4s %-4d %-4s %-3d no dumps" % (r.item, k, p["target"], 0))
                continue
            out.append("%-4s %-4d %-4s %-3d %-6s %-9s %-5s %-5s %-5s %-5s %-5s %-7s %-5s %-5s %-5s %-4s %-5s %-7s %-6s %-5s %s" % (
                r.item, k, p["target"], m["n"], fmt(m["peak"]), "%s-%s" % (fmt(m["peak_q1"], 0), fmt(m["peak_q3"], 0)),
                fmt(m["det6"], 2), fmt(m["det12"], 2), fmt(m["det37"], 2), fmt(m.get("raw")), m["peak_node"],
                fmt(m["nodes12"]), fmt(m["nodes_half"]), fmt(m.get("cent_err")), fmt(m.get("scatter")),
                m["runs"], m["longest"], fmt(m["longest_s"], 2), fmt(m["first"], 2), fmt(m["last"], 2), fmt(m.get("span_det12"), 2)))


def show_holds0(runs, out):
    out.append("")
    out.append("== holds, mode 0 (same inner window)")
    out.append("rate = reads/s in the window; pressed = share of reads with a pressed first point; cov = time share covered by pressed reads (gap cap 0.2 s);")
    out.append("prate = pressed reads per second of covered time; eps = pressed episodes, rel = reads with no point (releases);")
    out.append("lgap = longest time between two episodes; g02 = gaps between pressed reads above 0.2 s; err/scat as in the mode-5 table;")
    out.append("first/last as in the mode-5 table (episode of pressed reads); scov = cov between the start and the end of that episode (separates a late start from dropouts)")
    out.append("item hold tgt  reads rate  pressed cov   prate eps  rel  lgap  g02  err   scat  first  last  scov  median xy")
    for r in [r for r in runs if r.spec["mode"] == "0"]:
        for k, (p, m) in enumerate(r.rows.get("hold", []), 1):
            xy = "%d,%d" % tuple(round(v) for v in m["cent_med"]) if "cent_med" in m else "-"
            out.append("%-4s %-4d %-4s %-5d %-5s %-7s %-5s %-5s %-4d %-4d %-5s %-4d %-5s %-5s %-6s %-6s %-5s %s" % (
                r.item, k, p["target"], m["reads"], fmt(m["rate"]), fmt(m.get("pressed_share"), 2), fmt(m["cov"], 2),
                fmt(m.get("pressed_rate")), m["episodes"], m["releases"], fmt(m["longest_gap"], 2), m["gaps02"],
                fmt(m.get("cent_err")), fmt(m.get("scatter")), fmt(m["first"], 2), fmt(m["last"], 2), fmt(m.get("span_cov"), 2), xy))


def show_drags(runs, out):
    out.append("")
    out.append("== drags (inner window)")
    out.append("det12/37 = share of mode-5 dumps with peak >= 12/37 (mode 0: cov and pressed reads); span = centroid extent along the path as a share of its length,")
    out.append("span90 = 5th to 95th percentile of that extent; off = median and 90th percentile distance from the path line; snap = share of centroids within 10 units of a node column centre")
    out.append("item path n/reads  peak  det12 det37 cov   span  span90 off_med off_p90 snap  runs long long_s eps  lgap  first  last")
    for r in runs:
        for p, m in r.rows.get("drag", []):
            if r.spec["mode"] == "15":
                out.append("%-4s %-4s %-8d %-5s %-5s %-5s %-5s %-5s %-6s %-7s %-7s %-5s %-4s %-4s %-6s %-4s %-5s %-6s %s" % (
                    r.item, p["path"], m["n"], fmt(m.get("peak")), fmt(m.get("det12"), 2), fmt(m.get("det37"), 2), "-",
                    fmt(m.get("span"), 2), fmt(m.get("span90"), 2), fmt(m.get("off_med")), fmt(m.get("off_p90")),
                    fmt(m.get("snap"), 2), fmt(m.get("runs"), 0), fmt(m.get("longest"), 0), fmt(m.get("longest_s"), 2), "-", "-",
                    fmt(m.get("first"), 2), fmt(m.get("last"), 2)))
            else:
                out.append("%-4s %-4s %-8d %-5s %-5s %-5s %-5s %-5s %-6s %-7s %-7s %-5s %-4s %-4s %-6s %-4s %-5s %-6s %s" % (
                    r.item, p["path"], m["reads"], "-", "-", "-", fmt(m["cov"], 2), fmt(m.get("span"), 2), fmt(m.get("span90"), 2),
                    fmt(m.get("off_med")), fmt(m.get("off_p90")), "-", "-", "-", "-", m["episodes"], fmt(m["longest_gap"], 2),
                    fmt(m["first"], 2), fmt(m["last"], 2)))


def show_taps(runs, out):
    rows = [r for r in runs if r.spec.get("taps")]
    if not rows:
        return
    out.append("")
    out.append("== taps (mode 0; clusters of pressed reads, cluster gap as set per item)")
    out.append("onset = first pressed read minus the planned tap start; dur = last minus first pressed read; err = distance of the median position from T1")
    out.append("item planned clusters  idx onset  dur   reads  err")
    for r in rows:
        taps, cl = taps0(r.reads, r.phases, r.spec)
        out.append("%-4s %-7d %-8d" % (r.item, len(taps), len(cl)))
        for i, c in enumerate(cl, 1):
            near = min(taps, key=lambda p: abs(p["t0"] - c[0]["t"]))
            m = med_xy([(x["x"], x["y"]) for x in c])
            out.append("%-4s %-7s %-8s %-4d %-6s %-5s %-6d %s" % (
                "", "", "", i, fmt(c[0]["t"] - near["t0"], 2), fmt(c[-1]["t"] - c[0]["t"], 2), len(c), fmt(dist(m, TARGETS["T1"]))))


def pooled(runs, mode, out):
    sel = [r for r in runs if r.spec["mode"] == mode and r.spec["tool"] in POOL_TOOLS and r.rows.get("hold")]
    if not sel:
        return
    out.append("")
    out.append("== pooled holds, mode %s: median over holds of the per-hold values (n = holds), by tool and target class" % ("1/5" if mode == "15" else "0"))
    out.append("Classes by target geometry: T1, T5 lie on node centres, T3 on a row boundary, T2 on a column boundary, T4 on both. One run per tool and mode, so n is 1 to 2 holds per cell: small samples.")
    if mode == "15":
        keys = (("peak", 0), ("det12", 2), ("det37", 2), ("raw", 1), ("nodes12", 1), ("cent_err", 1), ("scatter", 1), ("longest", 0), ("first", 2), ("last", 2))
    else:
        keys = (("cov", 2), ("span_cov", 2), ("rate", 1), ("pressed_rate", 1), ("episodes", 0), ("releases", 0), ("longest_gap", 2), ("cent_err", 1), ("scatter", 1), ("first", 2))
    out.append("%-13s %-22s %-3s " % ("tool", "class", "n") + " ".join("%-9s" % k for k, _ in keys))
    for tool in POOL_TOOLS:
        for cls, names in CLASSES:
            ms = [m for r in sel if r.spec["tool"] == tool for p, m in r.rows["hold"] if p["target"] in names and (m.get("n") or m.get("reads") is not None)]
            if not ms:
                continue
            out.append("%-13s %-22s %-3d " % (tool, cls, len(ms)) + " ".join("%-9s" % fmt(med(m[k] for m in ms if m.get(k) is not None), nd) for k, nd in keys))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("batch")
    ap.add_argument("--items", default=",".join(ORDER))
    a = ap.parse_args()
    accepted = parse_summary(a.batch)
    runs = []
    for item in a.items.split(","):
        if item not in accepted:
            continue
        run, tries = accepted[item]
        run_dir = os.path.join(a.batch, "runs", run)
        if os.path.exists(os.path.join(run_dir, "out", "1-1.txt")):
            r = Run(item, run, run_dir, tries)
            r.compute()
            runs.append(r)
    out = []
    show_runs(runs, out)
    show_holds5(runs, out)
    show_holds0(runs, out)
    show_drags(runs, out)
    show_taps(runs, out)
    pooled(runs, "15", out)
    pooled(runs, "0", out)
    print("\n".join(out))


if __name__ == "__main__":
    main()

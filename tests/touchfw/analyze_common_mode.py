import argparse
import datetime
import glob
import hashlib
import json
import math
import os
import re
import statistics
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_pilot as cp
import score_batch_c as scb
import score_batch_f as sf

LOCAL_OFFSET_H = 1
BIN_S = 5.0
LEAD_END = sf.LEAD - sf.LEAD_TOL
MIN_BIN_DUMPS = 10
LOW_F_MAX = 4.0
MAINS = (49.5, 50.5)
SNAP_RE = re.compile(r"^(-?\d+)$")


def rows_of(path):
    return cp.lines_of(path)


def cut_at_end(rows):
    end = next((i for i, f in enumerate(rows) if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)
    return rows if end is None else rows[: end + 1]


def start_line(rows):
    return next((f for f in rows if f[0] == "T" and len(f) > 3 and f[3] == "start"), None)


def end_line(rows):
    return next((f for f in rows if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)


def end_fields(rows):
    e = end_line(rows)
    return {} if e is None else dict(x.split("=", 1) for x in e[4:] if "=" in x)


def is_p(f):
    return f[0] == "P" and len(f) >= 8


def dump_time(f, t0):
    return (int(f[2]) - t0) / 1e9


def select(rows, keep):
    t0 = int(start_line(rows)[1])
    out, skip = [], False
    for f in rows:
        if f[0] == "P":
            skip = is_p(f) and f[1] == "1" and f[6] == "270" and not keep(dump_time(f, t0))
            if skip:
                continue
        elif skip and f[0] == "C":
            continue
        if f[0] == "T" and len(f) > 3 and f[3] == "end":
            f = [("touch=0" if x.startswith("touch=") else x) for x in f]
        out.append(f)
    return out


def c_of_rows(rows, signal):
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(os.path.join(d, "out"))
        with open(os.path.join(d, "batch"), "w") as fh:
            fh.write("record 1 0 0 late\n")
        with open(os.path.join(d, "out", "1-1.txt"), "w") as fh:
            fh.write("\n".join(" ".join(f) for f in rows) + "\n")
        return scb.probe(d, 1, None, signal)


def mode5(rows):
    t0 = int(start_line(rows)[1])
    out = []
    for f in rows:
        if is_p(f) and f[1] == "5" and f[6] == "270":
            b = bytes.fromhex(f[7])
            if len(b) == 270:
                out.append((dump_time(f, t0), [(b[i] | b[104 + i] << 8) - (65536 if b[104 + i] & 0x80 else 0)
                                               for i in range(104)]))
    return out


def mode1(rows):
    t0 = int(start_line(rows)[1])
    return [(dump_time(f, t0), bytes.fromhex(f[7])) for f in rows
            if is_p(f) and f[1] == "1" and f[6] == "270" and len(f[7]) == 540]


def reset_time(rows):
    t0 = int(start_line(rows)[1])
    z = next((f for f in rows if f[0] == "Z"), None)
    return 0.0 if z is None else (int(z[1]) - t0) / 1e9


def ols(xs, ys):
    n = len(xs)
    if n < 3:
        return None
    xm, ym = statistics.fmean(xs), statistics.fmean(ys)
    sxx = sum((x - xm) ** 2 for x in xs)
    if sxx == 0:
        return None
    b = sum((x - xm) * (y - ym) for x, y in zip(xs, ys)) / sxx
    res = [y - ym - b * (x - xm) for x, y in zip(xs, ys)]
    se = math.sqrt(sum(r * r for r in res) / (n - 2) / sxx)
    return b, se, ym - b * xm


def pearson(xs, ys):
    if len(xs) < 3:
        return None
    return scb.pearson(xs, ys)


def ranks(xs):
    order = sorted(range(len(xs)), key=lambda i: xs[i])
    r = [0.0] * len(xs)
    i = 0
    while i < len(order):
        j = i
        while j + 1 < len(order) and xs[order[j + 1]] == xs[order[i]]:
            j += 1
        for k in range(i, j + 1):
            r[order[k]] = (i + j) / 2
        i = j + 1
    return r


def spearman(xs, ys):
    return pearson(ranks(xs), ranks(ys))


def lomb(ts, ys, freqs):
    ym = statistics.fmean(ys)
    var = statistics.pvariance(ys)
    y = [v - ym for v in ys]
    out = []
    for f in freqs:
        w = 2 * math.pi * f
        s2 = sum(math.sin(2 * w * t) for t in ts)
        c2 = sum(math.cos(2 * w * t) for t in ts)
        tau = math.atan2(s2, c2) / (2 * w)
        cs = [math.cos(w * (t - tau)) for t in ts]
        sn = [math.sin(w * (t - tau)) for t in ts]
        yc = sum(a * b for a, b in zip(y, cs))
        ys_ = sum(a * b for a, b in zip(y, sn))
        cc = sum(a * a for a in cs)
        ss = sum(a * a for a in sn)
        p = 0.5 * ((yc * yc / cc if cc else 0) + (ys_ * ys_ / ss if ss else 0)) / var if var else 0
        out.append((f, p))
    return out


def fap(z, m):
    return 1 - (1 - math.exp(-z)) ** max(1, m)


def model(signal):
    d = signal["definitions"]
    return d["R2 node offsets"]["a"], d["R2 comp step"]["delta"], d["R2 modal codes"]["comp"]


def per_dump_cm(rows, comp, signal):
    a, step, _ = model(signal)
    base = [a[i] + step * comp[i] for i in range(104)]
    return [(t, statistics.median(b[i] - base[i] for i in range(104))) for t, b in mode1(rows)]


def spectrum(series):
    ts = [t for t, _ in series]
    ys = [y for _, y in series]
    span = ts[-1] - ts[0]
    if len(ts) < 50 or span < 10 or statistics.pvariance(ys) == 0:
        return None
    dts = [b - a for a, b in zip(ts, ts[1:])]
    rate = 1 / statistics.median(dts)
    df = 1 / (4 * span)
    fmax = min(LOW_F_MAX, rate / 2)
    low = lomb(ts, ys, [df * k for k in range(2, int(fmax / df) + 1)])
    mains = lomb(ts, ys, [MAINS[0] + df * k for k in range(int((MAINS[1] - MAINS[0]) / df) + 1)])
    fl, pl = max(low, key=lambda x: x[1])
    fm, pm = max(mains, key=lambda x: x[1])
    r1 = pearson(ys[:-1], ys[1:])
    return {"rate": rate, "jitter_ms": statistics.pstdev(dts) * 1000, "low_f": fl, "low_z": pl,
            "low_fap": fap(pl, int(fmax * span)), "mains_f": fm, "mains_z": pm,
            "mains_fap": fap(pm, int((MAINS[1] - MAINS[0]) * span)), "lag1": r1}


def node_noise(rows):
    m1 = mode1(rows)
    if len(m1) < 3:
        return None
    return statistics.fmean(statistics.pstdev([b[i] for _, b in m1]) for i in range(104))


def read_guard(run):
    out = {}
    for f in rows_of(os.path.join(run, "guard.log")) or []:
        if len(f) > 2 and f[1] == "backlight":
            out["backlight"] = f[2].rstrip(",")
    return out


def read_snaps(run):
    out = []
    for f in rows_of(os.path.join(run, "seg", "snaps.log")) or []:
        if f[0] != "snap" or "zones:" not in f:
            continue
        cut = f.index("zones:")
        s = dict(x.split("=", 1) for x in f[2:cut] if "=" in x)
        z = {}
        for item in f[cut + 1:]:
            k, _, v = item.partition("=")
            if SNAP_RE.match(v):
                z[k.split(":")[-1]] = int(v) / 1000
        out.append((int(s["epoch"]), s.get("bl_power"), z))
    return out


def snaps_between(snaps, t0, t1):
    near = [s for s in snaps if t0 - 10 <= s[0] <= t1 + 90]
    if not near:
        return None
    soc = [s[2]["soc-thermal"] for s in near if "soc-thermal" in s[2]]
    gpu = [s[2]["gpu-thermal"] for s in near if "gpu-thermal" in s[2]]
    bl = sorted({s[1] for s in near if s[1] is not None})
    return {"soc": statistics.fmean(soc) if soc else None, "gpu": statistics.fmean(gpu) if gpu else None,
            "bl_power": "/".join(bl)}


def all_resets(run):
    out = []
    for p in glob.glob(os.path.join(run, "out", "*.txt")):
        rows = rows_of(p) or []
        t = next((f for f in rows if f[0] == "T" and len(f) > 2 and f[2].isdigit()), None)
        if t is None:
            continue
        boot = int(t[2]) / 1e9 - int(t[1]) / 1e9
        out += [boot + int(f[1]) / 1e9 for f in rows if f[0] == "Z"]
    return out


def windows(rows, signal, min_dumps=MIN_BIN_DUMPS):
    z = reset_time(rows)
    m1 = mode1(rows)
    if not m1:
        return []
    last = m1[-1][0]
    out = []
    k = 0
    while z + k * BIN_S < last:
        lo, hi = z + k * BIN_S, z + (k + 1) * BIN_S
        n = sum(1 for t, _ in m1 if lo <= t < hi)
        if n >= min_dumps:
            p = c_of_rows(select(rows, lambda t, lo=lo, hi=hi: lo <= t < hi), signal)
            if p["c"] is not None:
                out.append(((lo + hi) / 2 - z, p["c"], p["count"]))
        k += 1
    return out


def quiet_keep(rows, lead_only):
    d5 = mode5(rows)

    def keep(t):
        if lead_only and t >= LEAD_END:
            return False
        return not d5 or sf.quiet(d5, t)
    return keep


def item_record(session, run, n, it, signal, extra):
    tr = cp.last_try(run, n)
    rows = rows_of(os.path.join(run, "out", "%d-%d.txt" % (n, tr)))
    if not rows or start_line(rows) is None:
        return None
    rows = cut_at_end(rows)
    st = start_line(rows)
    mono, real = int(st[1]) / 1e9, int(st[2]) / 1e9
    ef = end_fields(rows)
    touched = ef.get("touch") not in (None, "0")
    rec = {"session": session, "run": os.path.basename(os.path.normpath(run)), "n": n, "try": tr,
           "item": " ".join(it[:2]), "mode": it[1], "epoch": real, "up": mono, "boot": real - mono,
           "touch": ef.get("touch"), "z": reset_time(rows)}
    full = c_of_rows(rows, signal) if not touched else {"c": None, "why": "touched"}
    rec["c_full"] = full["c"]
    rec["n_full"] = full.get("count")
    lead = c_of_rows(select(rows, quiet_keep(rows, True)), signal)
    rec["c_lead"], rec["n_lead"] = lead["c"], lead.get("count")
    quiet = c_of_rows(select(rows, quiet_keep(rows, False)), signal) if touched else full
    rec["c_quiet"], rec["n_quiet"] = quiet["c"], quiet.get("count")
    best = full if full["c"] is not None else quiet
    rec["c"] = best["c"]
    rec["basis"] = "full" if full["c"] is not None else "quiet"
    if best["c"] is None:
        rec["why"] = lead.get("why") or best.get("why")
        return rec
    rec["row0"] = best["row0"]
    rec["res_sd"] = statistics.pstdev(best["res"])
    comp = best["comp"]
    _, _, modal = model(signal)
    rec["code_mean"] = statistics.fmean(comp)
    rec["off_modal"] = sum(1 for i in range(104) if comp[i] != modal[i])
    rec["off_below"] = sum(1 for i in range(104) if comp[i] < modal[i])
    m1 = mode1(rows)
    rec["listen_noise"] = statistics.fmean(x for _, b in m1 for x in b[254:262])
    rec["listen_mean"] = statistics.fmean(x for _, b in m1 for x in b[262:270])
    rec["stat"] = hashlib.sha1(m1[0][1][215:251]).hexdigest()[:6]
    d = next((f for f in rows if f[0] == "D" and len(f) > 3), None)
    rec["dline"] = hashlib.sha1(d[3].encode()).hexdigest()[:6] if d else "-"
    rec["dur"] = m1[-1][0] - m1[0][0]
    rec["node_sd"] = node_noise(select(rows, quiet_keep(rows, False)) if touched else rows)
    rec.update(extra)
    rec["ld_lnoise"], rec["ld_nsd"] = lead_noise(rows)
    rec["res"] = best["res"]
    if touched:
        rec["bins"] = windows(select(rows, quiet_keep(rows, False)), signal, MIN_BIN_DUMPS // 2)
    if not touched:
        series = per_dump_cm(rows, comp, signal)
        ys = [y for _, y in series]
        rec["cm_sd"] = statistics.pstdev(ys) if len(ys) > 2 else None
        rec["spec"] = spectrum(series)
        rec["bins"] = windows(rows, signal)
    if len(rec.get("bins") or []) >= 3:
        fit = ols([b[0] for b in rec["bins"]], [b[1] for b in rec["bins"]])
        rec["in_slope"] = None if fit is None else (fit[0] * 1000, fit[1] * 1000)
    return rec


def accepted(session_dir):
    path = os.path.join(session_dir, "summary.txt")
    if not os.path.exists(path):
        return None
    out = set()
    for line in open(path):
        for m in re.finditer(r"(\S+-\d{6}) pass", line):
            out.add(m.group(1))
    return out


def run_dirs(spec):
    label, _, path = spec.partition("=")
    if not path:
        path, label = label, os.path.basename(os.path.normpath(label))
    if os.path.exists(os.path.join(path, "batch")):
        return label, [(path, True)]
    acc = accepted(path)
    runs = sorted(glob.glob(os.path.join(path, "runs", "*")), key=lambda p: os.path.basename(p).split("-")[-1])
    return label, [(r, acc is None or os.path.basename(r) in acc) for r in runs
                   if os.path.exists(os.path.join(r, "batch"))]


def collect(specs, signal):
    recs, resets, empty = [], [], []
    for spec in specs:
        label, runs = run_dirs(spec)
        got = 0
        for run, ok in runs:
            g = read_guard(run)
            snaps = read_snaps(run)
            resets += all_resets(run)
            for n, it in enumerate(cp.items(run), 1):
                if it[0] != "record" or "1" not in it[1] or it[1].endswith("t"):
                    continue
                rec = item_record(label, run, n, it, signal, {"backlight": g.get("backlight"), "accepted": ok})
                if rec is None:
                    continue
                th = snaps_between(snaps, rec["epoch"], rec["epoch"] + 20) if snaps else None
                if th:
                    rec.update(th)
                recs.append(rec)
                got += 1
        if not got:
            empty.append(label)
    return recs, resets, empty


def boots(recs):
    keys = []
    for r in sorted(recs, key=lambda r: r["epoch"]):
        k = next((k for k in keys if abs(k - r["boot"]) < 30), None)
        if k is None:
            keys.append(r["boot"])
            k = r["boot"]
        r["boot_id"] = "B%d" % (keys.index(k) + 1)
    return keys


def count_resets(recs, resets):
    resets = sorted(resets)
    for r in recs:
        own = r["epoch"] + r["z"]
        before = [z for z in resets if r["boot"] <= z < own - 0.5]
        r["resets_seen"] = len(before)
        r["since_reset"] = own - before[-1] if before else None


def lead_noise(rows):
    keep = quiet_keep(rows, True)
    m1 = [b for t, b in mode1(rows) if keep(t)]
    if len(m1) < 3:
        return None, None
    return (statistics.fmean(x for b in m1 for x in b[254:262]),
            statistics.fmean(statistics.pstdev([b[i] for b in m1]) for i in range(104)))


def fmt(x, f="%+.2f", none="-"):
    return none if x is None else f % x


def utc(e):
    return datetime.datetime.fromtimestamp(e, datetime.timezone.utc)


def table(recs):
    head = ("session", "run", "it", "mode", "utc", "loc", "boot", "up_s", "since_s", "c", "basis", "c_lead", "n_ld",
            "c_quiet", "row0", "res_sd", "code", "offm", "lmean", "lnoise", "cm_sd", "node_sd", "bl", "bl_pw",
            "soc", "gpu", "stat", "dline", "resets", "since_rst", "ld_lnoise", "ld_nsd", "acc")
    out = [" ".join(head)]
    first = {}
    for r in recs:
        first.setdefault(r["boot_id"], r["epoch"])
    for r in recs:
        u = utc(r["epoch"])
        out.append(" ".join(str(x) for x in (
            r["session"], r["run"], r["n"], r["mode"], u.strftime("%m-%d_%H:%M:%S"),
            (u + datetime.timedelta(hours=LOCAL_OFFSET_H)).strftime("%H:%M"), r["boot_id"], "%.0f" % r["up"],
            "%.0f" % (r["epoch"] - first[r["boot_id"]]), fmt(r["c"]), r["basis"], fmt(r["c_lead"]),
            r["n_lead"] or 0, fmt(r["c_quiet"]), fmt(r.get("row0")), fmt(r.get("res_sd"), "%.2f"),
            fmt(r.get("code_mean"), "%.2f"), r.get("off_modal", "-"), fmt(r.get("listen_mean"), "%.2f"),
            fmt(r.get("listen_noise"), "%.2f"), fmt(r.get("cm_sd"), "%.3f"), fmt(r.get("node_sd"), "%.3f"),
            r.get("backlight") or "-", r.get("bl_power") or "-", fmt(r.get("soc"), "%.1f"),
            fmt(r.get("gpu"), "%.1f"), r.get("stat", "-"), r.get("dline", "-"), r.get("resets_seen", "-"),
            fmt(r.get("since_reset"), "%.0f"), fmt(r.get("ld_lnoise"), "%.2f"), fmt(r.get("ld_nsd"), "%.2f"),
            "yes" if r.get("accepted") else "no")))
    return out


def session_summary(recs):
    out = ["session n_items utc_first local_first boot up_first_s c_first c_last c_mean c_min c_max slope_per_1000s(se) span_s"]
    by = {}
    for r in recs:
        if r["c"] is not None and r.get("accepted"):
            by.setdefault(r["session"], []).append(r)
    rows = []
    for s, rs in by.items():
        rs.sort(key=lambda r: r["epoch"])
        cs = [r["c"] for r in rs]
        fit = ols([r["epoch"] for r in rs], cs)
        u = utc(rs[0]["epoch"])
        rows.append((rs[0]["epoch"], "%s %d %s %s %s %.0f %+.2f %+.2f %+.2f %+.2f %+.2f %s %.0f" % (
            s, len(rs), u.strftime("%m-%d_%H:%M"), (u + datetime.timedelta(hours=LOCAL_OFFSET_H)).strftime("%H:%M"),
            rs[0]["boot_id"], rs[0]["up"], cs[0], cs[-1], statistics.fmean(cs), min(cs), max(cs),
            "-" if fit is None else "%+.2f(%.2f)" % (fit[0] * 1000, fit[1] * 1000),
            rs[-1]["epoch"] - rs[0]["epoch"])))
    out += [x for _, x in sorted(rows)]
    return out, by


def lead_bias(recs):
    pairs = [(r["c_full"], r["c_lead"]) for r in recs if r["c_full"] is not None and r["c_lead"] is not None]
    if not pairs:
        return ["no item with both a full and a lead c"]
    d = [b - a for a, b in pairs]
    return ["items with full and lead c: %d; lead - full: mean %+.3f, sd %.3f, min %+.2f, max %+.2f" % (
        len(d), statistics.fmean(d), statistics.pstdev(d), min(d), max(d))]


def within_items(recs):
    out = ["session run it n_bins c_first_bin c_last_bin slope_per_1000s(se) bins(t_from_reset:c)"]
    slopes = []
    first_step = []
    for r in recs:
        b = r.get("bins") or []
        if len(b) < 2:
            continue
        s = r.get("in_slope")
        if s:
            slopes.append(s)
        rest = [x[1] for x in b[1:]]
        first_step.append(b[0][1] - statistics.fmean(rest))
        out.append("%s %s %d %d %+.2f %+.2f %s %s" % (
            r["session"], r["run"], r["n"], len(b), b[0][1], b[-1][1],
            "-" if not s else "%+.1f(%.1f)" % s, " ".join("%.0f:%+.2f" % (t, c) for t, c, _ in b)))
    w = [1 / (s[1] ** 2) for s in slopes if s[1] > 0]
    v = [s[0] for s in slopes if s[1] > 0]
    if w:
        wm = sum(a * b for a, b in zip(w, v)) / sum(w)
        out.append("within-item slopes: %d items, median %+.1f, weighted mean %+.1f (se %.1f) counts per 1000 s" % (
            len(w), statistics.median(v), wm, 1 / math.sqrt(sum(w))))
    if first_step:
        out.append("first bin minus the rest of the item: %d items, mean %+.3f, sd %.3f" % (
            len(first_step), statistics.fmean(first_step), statistics.pstdev(first_step)))
    return out


def spectra(recs):
    out = ["session run it dumps rate_hz jitter_ms lag1 cm_sd node_sd cm_sd/(1.2533*node_sd/sqrt104) low_peak_hz z fap mains_peak_hz z fap"]
    for r in recs:
        s = r.get("spec")
        if not s:
            continue
        ratio = r["cm_sd"] / (1.2533 * r["node_sd"] / math.sqrt(104)) if r.get("node_sd") else None
        out.append("%s %s %d %d %.2f %.1f %+.2f %.3f %.3f %s %.3f %.1f %.2g %.3f %.1f %.2g" % (
            r["session"], r["run"], r["n"], r["n_full"] or 0, s["rate"], s["jitter_ms"], s["lag1"] or 0,
            r["cm_sd"], r["node_sd"] or 0, fmt(ratio, "%.2f"), s["low_f"], s["low_z"], s["low_fap"],
            s["mains_f"], s["mains_z"], s["mains_fap"]))
    return out


def lagged(times, temps, tau, at):
    if tau == 0:
        return interp(times, temps, at)
    t, y = times[0], temps[0]
    step = 5.0
    while t < at:
        t2 = min(at, t + step)
        y += (interp(times, temps, t2) - y) * (1 - math.exp(-(t2 - t) / tau))
        t = t2
    return y


def interp(ts, ys, t):
    if t <= ts[0]:
        return ys[0]
    for (a, ya), (b, yb) in zip(zip(ts, ys), zip(ts[1:], ys[1:])):
        if a <= t <= b:
            return ya if b == a else ya + (yb - ya) * (t - a) / (b - a)
    return ys[-1]


def thermal(recs, snap_series):
    out = []
    pts = [r for r in recs if r.get("soc") is not None and r["c"] is not None]
    if len(pts) < 4 or not snap_series:
        return ["fewer than 4 items with thermal snaps"]
    ts = [s[0] for s in snap_series]
    soc = [s[1] for s in snap_series]
    best = None
    out.append("tau_s k_counts_per_C(se) c0 rms n (c = c0 + k * soc lagged by a first-order filter, all items with snaps)")
    for tau in (0, 60, 120, 180, 240, 300, 420, 600, 900, 1200, 1800):
        xs = [lagged(ts, soc, tau, r["epoch"] + 10) for r in pts]
        fit = ols(xs, [r["c"] for r in pts])
        if fit is None:
            continue
        rms = math.sqrt(statistics.fmean((r["c"] - fit[2] - fit[0] * x) ** 2 for r, x in zip(pts, xs)))
        out.append("%d %+.3f(%.3f) %+.2f %.2f %d" % (tau, fit[0], fit[1], fit[2], rms, len(pts)))
        if best is None or rms < best[0]:
            best = (rms, tau, fit)
    if best:
        out.append("best tau %d s, k %+.3f per C, rms %.2f" % (best[1], best[2][0], best[0]))
    cseg = [r for r in pts if r["session"] == "CC"]
    if cseg:
        out.append("segment CC: epoch_offset soc_at_probe soc_lag_best c")
        for r in cseg:
            out.append("%.0f %.1f %.1f %+.2f" % (r["epoch"] - cseg[0]["epoch"], r["soc"],
                                                  lagged(ts, soc, best[1], r["epoch"] + 10), r["c"]))
    return out


def snap_series(specs):
    out = []
    for spec in specs:
        _, runs = run_dirs(spec)
        for run, _ in runs:
            for e, _, z in read_snaps(run):
                if "soc-thermal" in z:
                    out.append((e, z["soc-thermal"]))
    return sorted(set(out))


def covariates(recs, by, title=""):
    out = []
    items = [r for r in recs if r["c"] is not None and r.get("accepted")]
    by = {s: rs for s, rs in by.items() if any(r in items for r in rs)}
    names = (("hour_local", lambda r: ((r["epoch"] / 3600 + LOCAL_OFFSET_H) % 24)),
             ("uptime_s", lambda r: r["up"]), ("code_mean", lambda r: r["code_mean"]),
             ("off_modal", lambda r: r["off_modal"]), ("listen_mean", lambda r: r["listen_mean"]),
             ("listen_noise", lambda r: r["listen_noise"]), ("node_sd", lambda r: r["node_sd"]),
             ("row0", lambda r: r["row0"]), ("resets_seen", lambda r: r["resets_seen"]),
             ("ld_lnoise", lambda r: r["ld_lnoise"] or 0), ("ld_nsd", lambda r: r["ld_nsd"] or 0))
    out.append("%sper item (not independent; n items %d): covariate pearson spearman" % (title, len(items)))
    for name, fn in names:
        xs = [fn(r) for r in items]
        out.append("%s %s %s" % (name, fmt(pearson(xs, [r["c"] for r in items]), "%+.2f"),
                                 fmt(spearman(xs, [r["c"] for r in items]), "%+.2f")))
    sess = [(s, rs) for s, rs in by.items()]
    out.append("%sper session mean (n sessions %d): covariate pearson spearman" % (title, len(sess)))
    cm = [statistics.fmean(r["c"] for r in rs) for _, rs in sess]
    for name, fn in names:
        xs = [statistics.fmean(fn(r) for r in rs) for _, rs in sess]
        out.append("%s %s %s" % (name, fmt(pearson(xs, cm), "%+.2f"), fmt(spearman(xs, cm), "%+.2f")))
    return out


def spatial(recs):
    have = [r for r in recs if r.get("res") and r.get("accepted")]
    calm = [r for r in have if abs(r["c"]) < 0.5 and r["touch"] in (None, "0")]
    hot = [r for r in have if r["touch"] in (None, "0")]
    if len(calm) < 3 or not hot:
        return ["too few items for a spatial reference"]
    ref = [statistics.fmean(r["res"][i] for r in calm) for i in range(104)]
    top = max(hot, key=lambda r: r["c"])
    hm = [top["res"][i] - ref[i] for i in range(104)]
    out = ["reference: mean residual map of %d untouched items with |c| < 0.5; fingerprint: %s/%s item %d (c %+.2f) "
           "minus the reference" % (len(calm), top["session"], top["run"], top["n"], top["c"]),
           "session run it c corr_with_fingerprint row0 row12 cols01-cols67 map_sd"]
    for r in have:
        d = [r["res"][i] - ref[i] for i in range(104)]
        out.append("%s %s %d %+.2f %s %+.2f %+.2f %+.2f %.2f" % (
            r["session"], r["run"], r["n"], r["c"], fmt(pearson(hm, d), "%+.2f"), statistics.fmean(d[:8]),
            statistics.fmean(d[96:]), statistics.fmean(d[i] for i in range(104) if i % 8 < 2) -
            statistics.fmean(d[i] for i in range(104) if i % 8 > 5), statistics.pstdev(d)))
    return out


def boot_table(recs):
    out = ["boot boot_epoch_utc first_item last_item n_items c_first c_last"]
    by = {}
    for r in recs:
        if r["c"] is not None and r.get("accepted"):
            by.setdefault(r["boot_id"], []).append(r)
    for b, rs in sorted(by.items(), key=lambda x: x[1][0]["epoch"]):
        rs.sort(key=lambda r: r["epoch"])
        out.append("%s %s %s/%s %s/%s %d %+.2f %+.2f" % (
            b, utc(rs[0]["boot"]).strftime("%m-%d_%H:%M"), rs[0]["session"], rs[0]["run"],
            rs[-1]["session"], rs[-1]["run"], len(rs), rs[0]["c"], rs[-1]["c"]))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("session", nargs="+")
    ap.add_argument("--signal", required=True)
    a = ap.parse_args()
    with open(a.signal) as fh:
        signal = json.load(fh)
    recs, resets, empty = collect(a.session, signal)
    recs.sort(key=lambda r: r["epoch"])
    boots(recs)
    count_resets(recs, resets)
    sec = []
    sec += ["# 1. Items (c from the frozen v6 definition via score_batch_c.probe; basis full = every mode-1 dump, "
            "quiet = mode-1 dumps whose nearest mode-5 dump has no node >= %d; c_lead = quiet dumps before %.1f s)"
            % (sf.PRESENT_D, LEAD_END)]
    sec += table(recs)
    sec += ["sessions without a mode-1 item: %s" % (" ".join(empty) or "none")]
    nomeas = [r for r in recs if r["c"] is None]
    sec += ["items without c: %s" % ("; ".join("%s/%s/%d %s" % (r["session"], r["run"], r["n"], r.get("why"))
                                               for r in nomeas) or "none")]
    s, by = session_summary(recs)
    sec += ["", "# 2. Sessions (accepted items only)"] + s
    sec += ["", "# 3. Boots"] + boot_table(recs)
    sec += ["", "# 4. Lead against full record"] + lead_bias(recs)
    sec += ["", "# 5. Within items (c in %.0f s bins from the record's reset, >= %d dumps per bin)" % (
        BIN_S, MIN_BIN_DUMPS)] + within_items(recs)
    sec += ["", "# 6. Per-dump common mode: spectra and noise"] + spectra(recs)
    sec += ["", "# 7. Thermal (items with seg snaps)"] + thermal(recs, snap_series(a.session))
    sec += ["", "# 8. Covariates"] + covariates(recs, by)
    calm = {s for s, rs in by.items() if all(r["touch"] in (None, "0") for r in rs)}
    sec += covariates([r for r in recs if r["session"] in calm], by, "untouched sessions only, ")
    sec += ["", "# 9. Spatial fingerprint"] + spatial(recs)
    print("\n".join(sec))


if __name__ == "__main__":
    main()

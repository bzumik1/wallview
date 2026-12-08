import argparse
import json
import math
import os
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "..", "tools", "touchfw", "sim"))
import score_batch_f as sbf
import score_batch_f2 as sf2
import simmetrics
import stylus_metrics_f as smf

COL = 60.0
ROW = 480.0 / 13
TOUCH_D = 37
PRESENT_D = 12
PALM_D = 30
TARGETS = dict(smf.TARGETS, T6=(210, 400), C=(240, 240))
PATHS = smf.PATHS
SPEED = 125.0
EXT_PHASES = (("nothing", 5), ("ring", 20), ("circles", 20), ("free", 15), ("edges", 15), ("nothing", 15))
DTAP = dict(lead=3.0, n=10, every=1.2, cluster_gap=0.45)
MULTI15 = dict(lead=3.0, two=10.0, off=3.0, palm=6.0)
MULTI0 = dict(lead=3.0, two=8.0, off=3.0, palm=6.0)
REST = dict(lead=3.0, rest=15.0, circles=20.0)
COIN = dict(tool="coin", mode="15", lead=3.0, holds=("T1", "T2", "T3", "T4"), on=10.0, off=3.0)
RESET_HOLD = 3.0
HOLD_ITEMS = (("F04", "finger light"), ("F07", "finger firm"), ("F08", "coin"), ("S1", "rubber"), ("S3", "disc"))
HOLD0_ITEMS = (("F05", "finger light"), ("F06", "finger firm"), ("S2", "rubber"), ("S4", "disc"))
IDENTITY = ("F00", "F16")


def fmt(x, nd=1):
    return smf.fmt(x, nd)


def med(xs):
    return smf.med(xs)


def guide_gap(run):
    g = smf.guide_gap(run["path"])
    return g if g is not None else 0.0


def t_start(rows):
    return next(int(f[1]) for f in rows if f[0] == "T" and len(f) > 3 and f[3] == "start")


def rel(run, ns):
    return (ns - t_start(run["rows"])) / 1e9 - guide_gap(run)


def dumps(run):
    rec = sbf.record(run["file"])
    g = guide_gap(run)
    d1 = [(t - g, v) for m, t, v in rec if m == "1"]
    d5 = [(t - g, v) for m, t, v in rec if m == "5"]
    return d1, d5


def snapshots(run):
    out = []
    for f in run["full"]:
        if f[0] == "P" and f[1] == "4" and len(f) >= 8 and f[6] == "152":
            b = bytes.fromhex(f[7])
            if len(b) == 152:
                out.append((int(f[2]), b))
    return out


def peak(v):
    return max(abs(x) for x in v)


def nearest_boundary(x, pitch, n):
    return min(abs(x - pitch * i) for i in range(1, n))


def grid_place(x, y):
    dx, dy = nearest_boundary(x, COL, 8), nearest_boundary(y, ROW, 13)
    if dx <= 15 and dy <= 9:
        return "corner"
    if dx <= 15:
        return "col-bnd"
    if dy <= 9:
        return "row-bnd"
    return "inside"


def ext_phase(t):
    t0 = 0.0
    for name, d in EXT_PHASES:
        if t < t0 + d:
            return name
        t0 += d
    return "after"


def mode0_reads(run):
    reads = sf2.reads_of(run["rows"])
    for r in reads:
        r.tr = rel(run, r.t)
    return reads


def points(r):
    b, out = r.b, []
    for i in range(r.points):
        o = 0 if i == 0 else 7 + 5 * (i - 1)
        if o + 4 >= len(b):
            break
        out.append((b[o] >> 4, (b[o] & 0x0F) >> 1, (b[o + 1] << 4) | (b[o + 3] >> 4), (b[o + 2] << 4) | (b[o + 3] & 0x0F)))
    return out


def identity(session, out):
    out.append("== identity (F00 start, F16 end): info rows after reset")
    blocks = {}
    for item in IDENTITY:
        run = session["accepted"].get(item)
        if run is None:
            out.append("%s: no accepted run" % item)
            continue
        rows = []
        for name in sorted(os.listdir(os.path.join(run["path"], "out"))):
            if "restore" in name:
                continue
            with open(os.path.join(run["path"], "out", name), errors="replace") as fh:
                rows += [ln.rstrip() for ln in fh if ln[:1] == "d" and len(ln.split()) == 5]
        blocks[item] = rows
        out.append("%s %s: %s" % (item, run["name"], " | ".join(rows)))
    if len(blocks) == 2:
        same = blocks["F00"] == blocks["F16"] and bool(blocks["F00"])
        out.append("rows equal at start and end: %s" % ("yes" if same else "no"))
    out.append("")


def double_taps(session, out):
    run = session["accepted"].get("F02")
    out.append("== F02 double taps (mode 0, counter after every report)")
    if run is None:
        out.append("no accepted run")
        return {}
    reads = mode0_reads(run)
    steps = sf2.steps_of(reads)
    w0 = DTAP["lead"] - 0.5
    w1 = DTAP["lead"] + DTAP["n"] * DTAP["every"] + 1.0
    contacts = []
    cur = []
    for k, r in enumerate(reads):
        if not (w0 <= r.tr <= w1):
            continue
        if r.pressed:
            cur.append(k)
        elif cur:
            contacts.append(cur)
            cur = []
    if cur:
        contacts.append(cur)
    bursts = []
    for c in contacts:
        if bursts and reads[c[0]].tr - reads[bursts[-1][-1][-1]].tr <= DTAP["cluster_gap"]:
            bursts[-1].append(c)
        else:
            bursts.append([c])
    out.append("contact = consecutive pressed reads; burst = contacts less than %.2f s apart; off = first pressed read of the"
               " next contact minus last pressed read of the contact (host time), frames = counter difference over the"
               " same reads; between = reads without a pressed point in between (e0 = point with event 0, c0 = count 0);"
               " silent = largest counter step inside a contact (frames without a report)" % DTAP["cluster_gap"])
    out.append("burst cue_s  onset  contacts  durations_ms        off_ms   frames  between      silent  pos")
    offs, frames, merged, durs = [], [], 0, []
    for n, b in enumerate(bursts, 1):
        cue = DTAP["lead"] + round((reads[b[0][0]].tr - DTAP["lead"]) / DTAP["every"] - 0.5) * DTAP["every"]
        ds = [(reads[c[-1]].t - reads[c[0]].t) / 1e6 for c in b]
        durs += ds
        o_ms, fr, betw = [], [], []
        for a, c in zip(b, b[1:]):
            o_ms.append((reads[c[0]].t - reads[a[-1]].t) / 1e6)
            ca, cc = reads[a[-1]].ctr, reads[c[0]].ctr
            fr.append((cc - ca) % sf2.WRAP if None not in (ca, cc) else None)
            mid = reads[a[-1] + 1:c[0]]
            betw.append("%de0+%dc0" % (sum(1 for r in mid if r.ev0), sum(1 for r in mid if r.c0)))
        offs += o_ms
        frames += [f for f in fr if f is not None]
        if len(b) == 1:
            merged += 1
        silent = max((steps[k] or 0) for c in b for k in c[1:]) if any(len(c) > 1 for c in b) else 0
        xy = [(reads[k].x, reads[k].y) for c in b for k in c]
        m = smf.med_xy(xy)
        out.append("%-5d %-6.1f %-6.2f %-9d %-19s %-8s %-7s %-12s %-7s %.0f,%.0f" % (
            n, cue, reads[b[0][0]].tr - cue, len(b), ",".join("%.0f" % d for d in ds), ",".join("%.0f" % o for o in o_ms) or "-",
            ",".join(str(f) for f in fr) or "-", ",".join(betw) or "-", silent, m[0], m[1]))
    out.append("bursts %d (planned %d); resolved as two contacts %d; one contact (merged or single tap) %d" % (
        len(bursts), DTAP["n"], sum(1 for b in bursts if len(b) >= 2), merged))
    if offs:
        out.append("reported off-time: median %.0f ms, range %.0f-%.0f ms; frames median %s, range %s-%s; contact duration"
                   " median %.0f ms, range %.0f-%.0f ms" % (statistics.median(offs), min(offs), max(offs),
                                                            fmt(med(frames), 0), min(frames) if frames else "-",
                                                            max(frames) if frames else "-", statistics.median(durs),
                                                            min(durs), max(durs)))
    out.append("")
    return {"bursts": len(bursts), "merged": merged, "offs": offs}


def extended(session, item, out):
    run = session["accepted"].get(item)
    out.append("== %s extended guide (mode 0, %s)" % (item, run["sched"] if run else "-"))
    if run is None:
        out.append("no accepted run")
        return None
    cap = simmetrics.record_to_touchprobe(simmetrics.text_lines(run["file"]))
    tmp = os.path.join(os.environ.get("TMPDIR", "/tmp"), "analyze-f-%d-%s.txt" % (os.getpid(), item))
    with open(tmp, "w") as fh:
        fh.write("\n".join(cap) + "\n")
    try:
        m = simmetrics.analyse_file(tmp, 0.16)
    finally:
        os.unlink(tmp)
    a = sf2.F3(run["rows"])
    reads = a.reads
    for r in reads:
        r.tr = rel(run, r.t)
    contact_min = (m["contact_s"] or 0) / 60.0
    ratio = m["rate_moving"] / m["counter_moving"] if m["rate_moving"] and m["counter_moving"] else None
    out.append("touchmetrics definitions (simmetrics analyse, PR #24 equivalent): pressed reads %d, contact %s s (rest %s,"
               " moving %s); delivered reports/s %s (rest %s, moving %s); counter frames/s rest %s, moving %s;"
               " delivery ratio moving %s" % (m["pressed_reads"], fmt(m["contact_s"]), fmt(m["rest_s"]), fmt(m["moving_s"]),
                                              fmt(m["rate"]), fmt(m["rate_rest"]), fmt(m["rate_moving"]),
                                              fmt(m["counter_rest"]), fmt(m["counter_moving"]), fmt(ratio, 2)))
    out.append("rest jitter rms %s p95 %s units over %s s; path moving %s mm (0.16 mm/unit assumed); corner crossings %s"
               % (fmt(m["jitter_rms"], 2), fmt(m["jitter_p95"], 2), fmt(m["jitter_rest_s"]), fmt(m["path_moving_mm"], 0),
                  m["corner_crossings"]))
    out.append("dropouts %d (corner %d, near a column boundary %d, at rest %d), %s per minute of contact, %s per corner"
               " crossing, %s per 100 mm; durations p50 %s p90 %s max %s ms; lifts %d; silent gaps 0.4-1.5 s %s ms;"
               " snaps %d; x %s-%s, y %s-%s" % (
                   m["dropouts"], m["dropouts_corner"], m["dropouts_near_column"], m["dropouts_rest"],
                   fmt(m["dropouts"] / contact_min if contact_min else None, 2), fmt(m["dropouts_per_crossing"], 3),
                   fmt(m["dropouts_per_100mm"], 2), m["dropout_ms_p50"], m["dropout_ms_p90"], m["dropout_ms_max"],
                   m["lifts"], m["ambiguous_lifts"], m["snaps"], m["x_min"], m["x_max"], m["y_min"], m["y_max"]))
    out.append("dropouts (score_batch_f2.F3; t in guide time; place of the slot/return midpoint: corner = within 15 of a column"
               " and 9 of a row boundary; dx/dy = distance to the nearest column/row boundary; frames = counter steps from"
               " event-0 read to the next pressed read; thr = detect_thr of the 3 reports before)")
    out.append("t_s     phase    slot     return   mid      dx    dy    place    ms     frames  reads  thr")
    for d in a.dropouts:
        e0, back = reads[d["i"]], reads[d["back"]]
        slot = reads[d["i"] - 1] if d["i"] >= 1 and reads[d["i"] - 1].pressed else e0
        mx, my = (slot.x + back.x) / 2, (slot.y + back.y) / 2
        before = [reads[k].thr for k in range(max(0, d["i"] - 3), d["i"]) if reads[k].pressed]
        out.append("%-7.2f %-8s %-8s %-8s %-8s %-5.0f %-5.0f %-8s %-6.0f %-7s %-6d %s" % (
            e0.tr, ext_phase(e0.tr), "%d,%d" % (slot.x, slot.y), "%d,%d" % (back.x, back.y), "%.0f,%.0f" % (mx, my),
            nearest_boundary(mx, COL, 8), nearest_boundary(my, ROW, 13), grid_place(mx, my), (back.t - e0.t) / 1e6,
            d["step"] if d["step"] is not None else "-", d["back"] - d["i"], before))
    gaps = []
    pr = [r for r in reads if r.pressed]
    for p, q in zip(pr, pr[1:]):
        if 0.4e9 <= q.t - p.t <= 1.5e9:
            gaps.append((p, q))
    out.append("silent gaps 0.4-1.5 s between pressed reads (G-TIME-7 candidates): t_s, phase, ms, counter steps, frames/s in"
               " the gap, before -> after, distance")
    for p, q in gaps:
        cs = [r for r in reads if p.t <= r.t <= q.t]
        ctr = [(int(f[1]), int(f[3])) for f in run["rows"] if f[0] == "C" and len(f) > 4 and f[4] == "ok" and p.t <= int(f[1]) <= q.t]
        rate = ((ctr[-1][1] - ctr[0][1]) % sf2.WRAP) / ((ctr[-1][0] - ctr[0][0]) / 1e9) if len(ctr) >= 2 and ctr[-1][0] > ctr[0][0] else None
        nonp = [r for r in cs if not r.pressed]
        out.append("  %.2f %s %.0f ms, counter %s, %s frames/s, reads inside %d (e0 %d, c0 %d), %d,%d -> %d,%d, %.0f units" % (
            p.tr, ext_phase(p.tr), (q.t - p.t) / 1e6,
            (q.ctr - p.ctr) % sf2.WRAP if None not in (p.ctr, q.ctr) else "-", fmt(rate), len(nonp),
            sum(1 for r in nonp if r.ev0), sum(1 for r in nonp if r.c0), p.x, p.y, q.x, q.y,
            math.hypot(q.x - p.x, q.y - p.y)))
    t0 = 0.0
    spans = []
    for name, d in EXT_PHASES:
        spans.append((name, t0, t0 + d))
        t0 += d
    out.append("per guided phase: pressed reads, reads/s of covered time, dropouts, x/y range of pressed reads")
    for name, lo, hi in spans:
        if name == "nothing":
            continue
        ps = [r for r in pr if lo <= r.tr < hi]
        cov = smf.coverage([r.tr for r in ps], (lo, hi))
        drops = sum(1 for d in a.dropouts if lo <= reads[d["i"]].tr < hi)
        xs = [r.x for r in ps] or [0]
        ys = [r.y for r in ps] or [0]
        out.append("  %-8s %5.1f-%5.1f s  pressed %4d  cov %.2f  rate %5.1f  dropouts %d  x %d-%d  y %d-%d" % (
            name, lo, hi, len(ps), cov, len(ps) / (cov * (hi - lo)) if cov else 0, drops, min(xs), max(xs), min(ys), max(ys)))
    for name, lo, hi in spans:
        if name not in ("circles", "free"):
            continue
        xs = [r.x for r in pr if lo <= r.tr < hi and 60 <= r.x < 420]
        if xs:
            h = [0] * 6
            for x in xs:
                h[int((x % 60) // 10)] += 1
            out.append("  %s: reported x mod 60 in 10-unit bins (0 = column boundary, 30 = column centre), share of %d reads"
                       " with 60 <= x < 420: %s" % (name, len(xs), " ".join("%.2f" % (v / len(xs)) for v in h)))
    thr = [r.thr for r in pr if r.thr is not None]
    if thr:
        hist = {}
        for v in thr:
            hist[v] = hist.get(v, 0) + 1
        out.append("detect_thr over all pressed reads: %s" % ", ".join("%d: %d" % kv for kv in sorted(hist.items())))
    ctr_n, ctr_bad = a.counter_check()
    out.append("counter check: %d consecutive contact reads within 13.6 ms, %d with a step other than 1" % (ctr_n, ctr_bad))
    out.append("")
    return {"m": m, "dropouts": len(a.dropouts), "contact_min": contact_min, "gaps": [(p.tr, (q.t - p.t) / 1e6) for p, q in gaps]}


def profile_centroid(v):
    a = [max(0, x) for x in v]
    pk = max(range(104), key=lambda i: a[i])
    if a[pk] < PRESENT_D:
        return None
    pr, pc = divmod(pk, 8)
    sw = sx = sy = 0.0
    for r in range(max(0, pr - 1), min(13, pr + 2)):
        for c in range(max(0, pc - 1), min(8, pc + 2)):
            w = a[r * 8 + c]
            nx, ny = sbf.node_xy(r * 8 + c)
            sw += w
            sx += w * nx
            sy += w * ny
    return (sx / sw, sy / sw) if sw else None


def signal1(v, ref):
    return [ref[i] - v[i] for i in range(104)]


def idle_ref(d1, d5, lead):
    quiet = [v for t, v in d1 if t < lead - 0.5 and sbf.quiet(d5, t)]
    if len(quiet) < sbf.MIN_IDLE:
        return None
    return [statistics.fmean(v[i] for v in quiet) for i in range(104)]


def hold_rows(session, out):
    out.append("== holds: position against the drawn target (guide on the panel itself, screen x = raw Y, screen y = raw X)")
    out.append("mode 15: c5 = median mode-5 centroid (score_batch_f centroid, 0.3-peak cut), p5 = 3x3 profile centroid of"
               " mode 5, p1 = 3x3 profile centroid of mode 1 (idle reference minus raw); mode 0: rep = median reported point;"
               " dx/dy = measured minus target")
    out.append("item tool          hold tgt  c5_dx  c5_dy  p5_dx  p5_dy  p1_dx  p1_dy  rep_dx rep_dy  n")
    rows = []
    for item, tool in HOLD_ITEMS:
        run = session["accepted"].get(item)
        if run is None:
            continue
        spec = COIN if item == "F08" else smf.ITEMS[item]
        d1, d5 = dumps(run)
        ref = idle_ref(d1, d5, spec["lead"])
        for k, ph in enumerate(p for p in smf.build_phases(spec) if p["act"] == "hold"):
            w = smf.inner(ph)
            v5 = [v for t, v in d5 if smf.in_win(t, w)]
            v1 = [v for t, v in d1 if smf.in_win(t, w)]
            tg = TARGETS[ph["target"]]
            c5 = [c for c in (sbf.centroid(v) for v in v5) if c]
            p5 = [c for c in (profile_centroid(v) for v in v5) if c]
            p1 = [c for c in (profile_centroid(signal1(v, ref)) for v in v1) if c] if ref else []
            cells = []
            for pts in (c5, p5, p1):
                if pts:
                    m = smf.med_xy(pts)
                    cells += [m[0] - tg[0], m[1] - tg[1]]
                else:
                    cells += [None, None]
            rows.append((item, tool, ph["target"], cells[:2], "15"))
            out.append("%-4s %-13s %-4d %-4s %s %-6s %-6s %d" % (item, tool, k + 1, ph["target"],
                                                                 " ".join("%-6s" % fmt(c, 0) for c in cells), "-", "-", len(v5)))
    for item, tool in HOLD0_ITEMS:
        run = session["accepted"].get(item)
        if run is None:
            continue
        spec = smf.ITEMS[item]
        reads = smf.load_reads(run["file"])
        g = guide_gap(run)
        for k, ph in enumerate(p for p in smf.build_phases(spec) if p["act"] == "hold"):
            w = smf.inner(ph)
            xy = [(r["x"], r["y"]) for r in reads if r["pressed"] and smf.in_win(r["t"] - g, w)]
            tg = TARGETS[ph["target"]]
            if not xy:
                continue
            m = smf.med_xy(xy)
            rows.append((item, tool, ph["target"], [m[0] - tg[0], m[1] - tg[1]], "0"))
            out.append("%-4s %-13s %-4d %-4s %s %-6s %-6s %d" % (item, tool, k + 1, ph["target"], " ".join(["-     "] * 6),
                                                                 fmt(m[0] - tg[0], 0), fmt(m[1] - tg[1], 0), len(xy)))
    out.append("per target, median dx,dy over items (mode-15 c5 and mode-0 reports separately; finger = finger light,"
               " finger firm, coin; stylus = rubber, disc)")
    for tg in ("T1", "T2", "T3", "T4", "T5"):
        cells = []
        for mode in ("15", "0"):
            for group in (("finger light", "finger firm", "coin"), ("rubber", "disc")):
                ds = [r[3] for r in rows if r[2] == tg and r[4] == mode and r[1] in group and r[3][0] is not None]
                cells.append("%s/%s (n %d)" % (fmt(med(d[0] for d in ds), 0), fmt(med(d[1] for d in ds), 0), len(ds))
                             if ds else "-")
        out.append("  %s %s: mode 15 finger %s, stylus %s; mode 0 finger %s, stylus %s" % (
            tg, TARGETS[tg], cells[0], cells[1], cells[2], cells[3]))
    out.append("")


def runs_below(flags):
    best = cur = n = 0
    for f in flags:
        if f:
            cur += 1
            best = max(best, cur)
        else:
            if cur:
                n += 1
            cur = 0
    if cur:
        n += 1
    return n, best


def jitter(pts):
    if len(pts) < 3:
        return None
    d = [math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(pts, pts[1:])]
    return math.sqrt(statistics.fmean(x * x for x in d) / 2)


def tremor(session, out):
    out.append("== F08 coin against finger holds (mode 15; inner window 1.8 s after the planned start to 0.2 s before the end)")
    out.append("peak = median largest |mode-5| (q1-q3); n12 = median nodes >= 12; n30 = nodes >= 30; scat = radial rms of"
               " c5 about its median; jit = dump-to-dump c5 jitter rms (difference / sqrt 2, removes slow drift);"
               " <37, <12 = share of dumps whose peak is below; run37 = runs below 37 / longest (dumps); pjit = jitter of the 3x3"
               " profile centroid p5; n = dumps")
    out.append("item tool          tgt  peak  q1-q3     n12  n30  scat  jit   pjit  <37   <12   run37  n")
    agg = {}
    for item, tool in (("F04", "finger light"), ("F07", "finger firm"), ("F08", "coin")):
        run = session["accepted"].get(item)
        if run is None:
            continue
        spec = COIN if item == "F08" else smf.ITEMS[item]
        d1, d5 = dumps(run)
        for ph in (p for p in smf.build_phases(spec) if p["act"] == "hold"):
            if ph["target"] not in ("T1", "T2", "T3", "T4"):
                continue
            w = smf.inner(ph)
            v5 = [v for t, v in d5 if smf.in_win(t, w)]
            if not v5:
                continue
            pk = [peak(v) for v in v5]
            cs = [c for c in (sbf.centroid(v) for v in v5) if c]
            n12 = statistics.median(sum(1 for x in v if abs(x) >= PRESENT_D) for v in v5)
            n30 = statistics.median(sum(1 for x in v if abs(x) >= PALM_D) for v in v5)
            sc, jt = smf.rms_about_median(cs), jitter(cs)
            pj = jitter([c for c in (profile_centroid(v) for v in v5) if c])
            b37 = sum(1 for p in pk if p < TOUCH_D) / len(pk)
            b12 = sum(1 for p in pk if p < PRESENT_D) / len(pk)
            nr, lr = runs_below([p < TOUCH_D for p in pk])
            agg.setdefault(tool, []).append((statistics.median(pk), sc, jt, b37, n12))
            out.append("%-4s %-13s %-4s %-5.0f %-9s %-4.0f %-4.0f %-5s %-5s %-5s %-5.2f %-5.2f %-6s %d" % (
                item, tool, ph["target"], statistics.median(pk), "%.0f-%.0f" % (smf.quant(pk, 0.25), smf.quant(pk, 0.75)),
                n12, n30, fmt(sc), fmt(jt), fmt(pj), b37, b12, "%d/%d" % (nr, lr), len(v5)))
    for tool, xs in agg.items():
        out.append("  %-13s median over holds: peak %.0f, scat %s, jit %s, share below 37 %.2f, nodes >= 12 %.0f (n %d holds)" % (
            tool, statistics.median(x[0] for x in xs), fmt(med(x[1] for x in xs if x[1] is not None)),
            fmt(med(x[2] for x in xs if x[2] is not None)), statistics.median(x[3] for x in xs),
            statistics.median(x[4] for x in xs), len(xs)))
    out.append("")


def dot_pos(path, s):
    (ax, ay), (bx, by) = path
    length = math.hypot(bx - ax, by - ay)
    u = (max(0.0, s) * SPEED) % (2 * length)
    f = (u if u < length else 2 * length - u) / length
    return f * length, (1 if u < length else -1)


def drag_fit(samples, path, t0, t1):
    (ax, ay), (bx, by) = path
    length = math.hypot(bx - ax, by - ay)
    ux, uy = (bx - ax) / length, (by - ay) / length
    pts = [(t, (x - ax) * ux + (y - ay) * uy, -(x - ax) * uy + (y - ay) * ux) for t, x, y in samples if t0 <= t <= t1]
    best = None
    for lag_ms in range(-300, 1001, 10):
        lag = lag_ms / 1000.0
        res = [p - dot_pos(path, t - t0 - lag)[0] for t, p, _ in pts]
        if not res:
            continue
        err = statistics.median(abs(r) for r in res)
        if best is None or err < best[1]:
            best = (lag, err)
    if best is None:
        return None
    lag = best[0]
    rows = []
    for t, p, q in pts:
        d, sgn = dot_pos(path, t - t0 - lag)
        rows.append((d, p - d, q, sgn))
    return lag, best[1], rows, length


def drag_section(session, out):
    out.append("== drags against the moving dot (dot at %g raw units/s, back and forth along the path, started at the phase"
               " start; guide on the panel)" % SPEED)
    out.append("lag = best time shift of the dot (finger behind the dot when positive), med|res| = median |along-path residual|"
               " at that lag; perp = median perpendicular offset (signed; path B lies on the column boundary x = 240);"
               " res by dot position: median along-path residual in 30-unit bins of dot position (both directions pooled)")
    specs = [("F09", "finger", "c5", ("A", "B", "C"), smf.ITEMS["F09"]),
             ("F09", "finger", "p5", ("A", "B", "C"), smf.ITEMS["F09"]),
             ("F09", "finger", "p1", ("A", "B", "C"), smf.ITEMS["F09"]),
             ("S1", "rubber", "c5", ("A",), smf.ITEMS["S1"]), ("S1", "rubber", "p5", ("A",), smf.ITEMS["S1"]),
             ("S1", "rubber", "p1", ("A",), smf.ITEMS["S1"]), ("S3", "disc", "c5", ("A",), smf.ITEMS["S3"]),
             ("S3", "disc", "p5", ("A",), smf.ITEMS["S3"]), ("S3", "disc", "p1", ("A",), smf.ITEMS["S3"]),
             ("S2", "rubber", "rep", ("A",), smf.ITEMS["S2"]), ("S4", "disc", "rep", ("A",), smf.ITEMS["S4"])]
    out.append("item tool    est  path lag_s  med|res| perp   n    res by dot position (bin start:residual)")
    profiles = {}
    transfer = {}
    for item, tool, est, paths, spec in specs:
        run = session["accepted"].get(item)
        if run is None:
            continue
        g = guide_gap(run)
        if est == "rep":
            samples = [(r["t"] - g, r["x"], r["y"]) for r in smf.load_reads(run["file"]) if r["pressed"]]
        else:
            d1, d5 = dumps(run)
            if est == "p1":
                ref = idle_ref(d1, d5, spec["lead"])
                cs = [(t, profile_centroid(signal1(v, ref))) for t, v in d1] if ref else []
            elif est == "p5":
                cs = [(t, profile_centroid(v)) for t, v in d5]
            else:
                cs = [(t, sbf.centroid(v)) for t, v in d5]
            samples = [(t, c[0], c[1]) for t, c in cs if c]
        for ph in (p for p in smf.build_phases(spec) if p["act"] == "drag" and p["path"] in paths):
            fit = drag_fit(samples, PATHS[ph["path"]], ph["t0"], ph["t1"])
            if fit is None:
                continue
            lag, err, rows, length = fit
            bins = {}
            fine = {}
            for d, res, q, sgn in rows:
                bins.setdefault(int(d // 30) * 30, []).append(res)
                fine.setdefault(int(d // 10) * 10, []).append(d + res)
            transfer[(item, tool, est, ph["path"])] = fine
            prof = " ".join("%d:%+.0f" % (b, statistics.median(v)) for b, v in sorted(bins.items()) if len(v) >= 3)
            profiles[(item, est, ph["path"])] = bins
            out.append("%-4s %-7s %-4s %-4s %-6.2f %-8.1f %-6s %-4d %s" % (
                item, tool, est, ph["path"], lag, err, fmt(statistics.median(q for _, _, q, _ in rows), 0), len(rows), prof))
    out.append("column/row folding (path A runs along x from 150 to 330: column boundaries at 180, 240, 300; path B along y"
               " from 100 to 380: row boundaries every 36.9)")
    for item, est in (("F09", "c5"), ("F09", "p5"), ("F09", "p1"), ("S2", "rep"), ("S4", "rep"), ("S1", "c5"), ("S1", "p5"),
                      ("S1", "p1"), ("S3", "c5"), ("S3", "p5"), ("S3", "p1")):
        bins = profiles.get((item, est, "A"))
        if not bins:
            continue
        fold = {}
        for b, v in bins.items():
            x = 150 + b + 15
            phase = (x % 60)
            fold.setdefault(int(phase // 30), []).extend(v)
        out.append("  %s %s path A: residual in the half column left of a node centre (x mod 60 in 0-30) %s, right"
                   " (30-60) %s" % (item, est, fmt(med(fold.get(0, [])), 1), fmt(med(fold.get(1, [])), 1)))
    out.append("transfer along path A (x = 150 + position): measured x (median) per 10-unit bin of dot x; column boundaries"
               " at 180, 240, 300, centres at 150, 210, 270, 330")
    for key, fine in transfer.items():
        if key[3] != "A":
            continue
        out.append("  %-4s %-7s %-4s %s" % (key[0], key[1], key[2], " ".join(
            "%d:%.0f" % (150 + b, 150 + statistics.median(v)) for b, v in sorted(fine.items()) if len(v) >= 3)))
    out.append("footprint and speed (F09, mode 5): nodes >= 12 and columns/rows with a node >= 12 per dump (median);"
               " speed = median |along-path step| / dump interval of c5 against the dot's %g units/s" % SPEED)
    run = session["accepted"].get("F09")
    if run is not None:
        d1, d5 = dumps(run)
        for ph in (p for p in smf.build_phases(smf.ITEMS["F09"]) if p["act"] == "drag"):
            w = smf.inner(ph)
            v5 = [(t, v) for t, v in d5 if smf.in_win(t, w)]
            n12 = [sum(1 for x in v if x >= PRESENT_D) for _, v in v5]
            cols = [len({i % 8 for i in range(104) if v[i] >= PRESENT_D}) for _, v in v5]
            rws = [len({i // 8 for i in range(104) if v[i] >= PRESENT_D}) for _, v in v5]
            cs = [(t, sbf.centroid(v)) for t, v in v5]
            cs = [(t, c) for t, c in cs if c]
            path = PATHS[ph["path"]]
            (ax, ay), (bx, by) = path
            length = math.hypot(bx - ax, by - ay)
            ux, uy = (bx - ax) / length, (by - ay) / length
            sp = [abs(((c2[0] - c1[0]) * ux + (c2[1] - c1[1]) * uy) / (t2 - t1)) for (t1, c1), (t2, c2) in zip(cs, cs[1:])
                  if 0 < t2 - t1 < 0.2]
            if not sp:
                out.append("  %s: no centroids" % ph["path"])
                continue
            out.append("  %s: nodes >= 12 median %.0f (range %d-%d), columns %.0f, rows %.0f, speed median %.0f units/s"
                       " (p10 %.0f, p90 %.0f), peak median %.0f" % (
                           ph["path"], statistics.median(n12), min(n12), max(n12), statistics.median(cols),
                           statistics.median(rws), statistics.median(sp), smf.quant(sp, 0.1), smf.quant(sp, 0.9),
                           statistics.median(peak(v) for _, v in v5)))
    out.append("")


def local_peaks(v, thr=TOUCH_D):
    out = []
    for i in range(104):
        if v[i] < thr:
            continue
        r, c = divmod(i, 8)
        nb = [rr * 8 + cc for rr in range(max(0, r - 1), min(13, r + 2)) for cc in range(max(0, c - 1), min(8, c + 2))
              if (rr, cc) != (r, c)]
        if all(v[i] > v[j] or (v[i] == v[j] and i < j) for j in nb):
            sub = [0] * 104
            for rr in range(max(0, r - 1), min(13, r + 2)):
                for cc in range(max(0, c - 1), min(8, c + 2)):
                    sub[rr * 8 + cc] = v[rr * 8 + cc]
            out.append((v[i], profile_centroid(sub)))
    return out


def multi_windows(spec):
    a = spec["lead"]
    two = (a + 1.0, a + spec["two"] - 0.5)
    palm0 = a + spec["two"] + spec["off"]
    return two, (palm0 + 1.0, palm0 + spec["palm"] - 0.5), (palm0 - 0.5, palm0 + spec["palm"] + 1.5)


def multi(session, out):
    out.append("== F12 two fingers and palm (mode 15)")
    run = session["accepted"].get("F12")
    if run is not None:
        d1, d5 = dumps(run)
        two, palm, _ = multi_windows(MULTI15)
        v5 = [v for t, v in d5 if smf.in_win(t, two)]
        npk = [len(local_peaks(v)) for v in v5]
        hist = {k: npk.count(k) for k in sorted(set(npk))}
        pairs = []
        for v in v5:
            pk = sorted(local_peaks(v), reverse=True)[:2]
            if len(pk) == 2 and pk[0][1] and pk[1][1]:
                a, b = sorted([pk[0][1], pk[1][1]], key=lambda c: c[1])
                pairs.append((a, b, pk[0][0], pk[1][0]))
        out.append("two-finger window %.1f-%.1f s: %d dumps; local maxima >= 37 per dump %s" % (two[0], two[1], len(v5), hist))
        if pairs:
            a = smf.med_xy([p[0] for p in pairs])
            b = smf.med_xy([p[1] for p in pairs])
            out.append("  two peaks in %d dumps: upper point median %.0f,%.0f (T1 %s, off %.0f), lower %.0f,%.0f (T6 %s, off"
                       " %.0f), distance %.0f units (planned %.0f), peaks median %.0f / %.0f" % (
                           len(pairs), a[0], a[1], TARGETS["T1"], smf.dist(a, TARGETS["T1"]), b[0], b[1], TARGETS["T6"],
                           smf.dist(b, TARGETS["T6"]), statistics.median(smf.dist(p[0], p[1]) for p in pairs),
                           smf.dist(TARGETS["T1"], TARGETS["T6"]), statistics.median(max(p[2], p[3]) for p in pairs),
                           statistics.median(min(p[2], p[3]) for p in pairs)))
        v5p = [v for t, v in d5 if smf.in_win(t, palm)]
        if v5p:
            out.append("palm window %.1f-%.1f s: %d dumps; nodes >= 12 median %.0f, >= 30 median %.0f (firmware palm rule: more"
                       " than 30 nodes above 30), share of dumps with more than 30 nodes >= 30: %.2f; peak median %.0f;"
                       " nodes <= -12 median %.0f" % (
                           palm[0], palm[1], len(v5p), statistics.median(sum(1 for x in v if x >= 12) for v in v5p),
                           statistics.median(sum(1 for x in v if x >= PALM_D) for v in v5p),
                           sum(1 for v in v5p if sum(1 for x in v if x >= PALM_D) > 30) / len(v5p),
                           statistics.median(peak(v) for v in v5p), statistics.median(sum(1 for x in v if x <= -12) for v in v5p)))
            rows_zero = statistics.median(sum(1 for r in range(13) if all(v[r * 8 + c] == 0 for c in range(8))) for v in v5p)
            out.append("  rows entirely zero in a palm dump (unconverted): median %.0f of 13" % rows_zero)
    out.append("== F13 two fingers and palm (mode 0, counter after every report)")
    run = session["accepted"].get("F13")
    if run is None:
        out.append("no accepted run")
        out.append("")
        return
    reads = mode0_reads(run)
    two, palm, palm_wide = multi_windows(MULTI0)
    tw = [r for r in reads if two[0] <= r.tr <= two[1]]
    cnt = {}
    for r in tw:
        cnt[r.points] = cnt.get(r.points, 0) + 1
    out.append("two-finger window %.1f-%.1f s: %d reads, point counts %s" % (two[0], two[1], len(tw), cnt))
    pts2 = [points(r) for r in tw if r.points >= 2]
    if pts2:
        ids = {}
        for ps in pts2:
            for pid, st, x, y in ps[:2]:
                ids.setdefault(pid, []).append((x, y))
        for pid, xy in sorted(ids.items()):
            m = smf.med_xy(xy)
            near = min(("T1", "T6"), key=lambda k: smf.dist(m, TARGETS[k]))
            out.append("  id %d: %d reads, median %.0f,%.0f, nearest %s (off %.0f), rms %.1f" % (
                pid, len(xy), m[0], m[1], near, smf.dist(m, TARGETS[near]), smf.rms_about_median(xy) or 0))
        ds = [smf.dist(ps[0][2:4], ps[1][2:4]) for ps in pts2]
        out.append("  distance between the two points: median %.0f, range %.0f-%.0f units" % (statistics.median(ds), min(ds), max(ds)))
    first2 = next((r for r in reads if r.points >= 2), None)
    if first2:
        out.append("  first read with two points at %.2f s; first pressed read at %.2f s" % (
            first2.tr, next(r.tr for r in reads if r.pressed)))
    pw = [r for r in reads if palm_wide[0] <= r.tr <= palm_wide[1]]
    out.append("palm window %.1f-%.1f s (wide): %d reads" % (palm_wide[0], palm_wide[1], len(pw)))
    rows = run["rows"]
    for r in pw:
        kind = "palm empty report" if r.palm else ("count %d" % r.points)
        rise = next((int(f[1]) for f in rows[r.row + 1:] if f[0] == "R"), None)
        extra = ""
        if r.fall is not None and rise is not None:
            extra = "INT low %.2f ms (F to R; the tool polls INT and reads the report, the counter and acks inside this time)" % (
                (rise - r.fall) / 1e6)
        pp = points(r)
        out.append("  %.2f s %s (bytes 0-6 %s) ctr %s %s %s" % (r.tr, kind, r.b[:7].hex(), r.ctr,
                                                               " ".join("id%d st%d %d,%d" % p for p in pp), extra))
    palm_reads = [r for r in reads if r.palm]
    if len(palm_reads) >= 2:
        out.append("  palm empty reports %d, intervals %s s, counter steps %s" % (
            len(palm_reads), ", ".join("%.2f" % ((b.t - a.t) / 1e9) for a, b in zip(palm_reads, palm_reads[1:])),
            ", ".join(str((b.ctr - a.ctr) % sf2.WRAP) if None not in (a.ctr, b.ctr) else "-"
                      for a, b in zip(palm_reads, palm_reads[1:]))))
    lows = []
    for r in reads:
        if r.pressed and r.fall is not None:
            nxt = next((f for f in rows[r.row + 1:] if f[0] in ("R", "F")), None)
            if nxt is not None and nxt[0] == "R":
                lows.append((int(nxt[1]) - r.fall) / 1e6)
    if lows:
        out.append("  comparison: INT low (F to R) of pressed reports median %.2f ms, p10 %.2f, p90 %.2f (n %d)" % (
            statistics.median(lows), smf.quant(lows, 0.1), smf.quant(lows, 0.9), len(lows)))
    ctr = [(int(f[1]), int(f[3])) for f in rows if f[0] == "C" and len(f) > 4 and f[4] == "ok"]
    seg = [(t, c) for t, c in ctr if palm[0] <= rel(run, t) <= palm[1]]
    if len(seg) >= 2:
        out.append("  counter rate inside the palm window %.1f frames/s" % (
            ((seg[-1][1] - seg[0][1]) % sf2.WRAP) / ((seg[-1][0] - seg[0][0]) / 1e9)))
    out.append("")


def rest_circles(session, out):
    out.append("== F14 rest then slow circles (mode 15): finger kept on the glass through the change at %.0f s" % (
        REST["lead"] + REST["rest"]))
    run = session["accepted"].get("F14")
    if run is None:
        out.append("no accepted run")
        out.append("")
        return
    d1, d5 = dumps(run)
    change = REST["lead"] + REST["rest"]
    end = change + REST["circles"]
    for name, w in (("rest", (REST["lead"] + 1.0, change)), ("circles", (change, end - 0.2))):
        pk = [peak(v) for t, v in d5 if smf.in_win(t, w)]
        nr, lr = runs_below([p < TOUCH_D for p in pk])
        n12, l12 = runs_below([p < PRESENT_D for p in pk])
        out.append("%-7s %.1f-%.1f s: %d dumps, peak median %.0f (min %.0f), below 37 %.2f (%d runs, longest %d dumps),"
                   " below 47 %.2f, below 12 %.2f (%d runs, longest %d)" % (
                       name, w[0], w[1], len(pk), statistics.median(pk), min(pk), sum(1 for p in pk if p < TOUCH_D) / len(pk),
                       nr, lr, sum(1 for p in pk if p < 47) / len(pk), sum(1 for p in pk if p < PRESENT_D) / len(pk), n12, l12))
    ts = [t for t, v in d5 if REST["lead"] + 1.0 <= t <= end]
    gaps = [b - a for a, b in zip(ts, ts[1:])]
    out.append("mode-5 dump spacing %.1f-%.1f s: median %.3f s, max %.3f s (an undetected gap of 0.45 s would span about %d dumps)"
               % (REST["lead"] + 1.0, end, statistics.median(gaps), max(gaps), int(0.45 / statistics.median(gaps))))
    out.append("dumps from %.1f to %.1f s (t, peak, nodes >= 12, c5):" % (change - 1.0, change + 3.0))
    line = []
    for t, v in d5:
        if change - 1.0 <= t <= change + 3.0:
            c = sbf.centroid(v)
            line.append("%.2f:%d/%d/%s" % (t, peak(v), sum(1 for x in v if x >= PRESENT_D),
                                           "%.0f,%.0f" % c if c else "-"))
    for k in range(0, len(line), 8):
        out.append("  " + " ".join(line[k:k + 8]))
    low = [(t, peak(v)) for t, v in d5 if REST["lead"] + 1.0 <= t <= end and peak(v) < TOUCH_D]
    out.append("every dump below 37 between %.1f and %.1f s: %s" % (REST["lead"] + 1.0, end,
                                                                   ", ".join("%.2f:%d" % x for x in low) or "none"))
    out.append("")


def reset_hold(session, out):
    out.append("== F15 finger on T1 across the reset (record 415; both runs, the first was a check redo)")
    t1 = 5 * 8 + 3
    for name in sorted(n for n in session["runs"] if n.startswith("F15-")):
        run = session["runs"][name]
        if run["file"] is None:
            continue
        acc = session["accepted"].get("F15")
        rec = sbf.record(run["file"])
        d1 = [(t, v) for m, t, v in rec if m == "1"]
        d5 = [(t, v) for m, t, v in rec if m == "5"]
        t0 = t_start(run["full"])
        z = next(((int(f[1]) - t0) / 1e9 for f in run["full"] if f[0] == "Z"), None)
        first_d = next((f for f in run["full"] if f[0] == "D"), None)
        out.append("%s (%s): reset at %.2f s after T start; first report after the reset %s" % (
            name, "accepted" if acc and acc["name"] == name else "redo", z if z is not None else -1,
            first_d[3][:14] if first_d else "-"))
        neg = [(t, min(v)) for t, v in d5]
        lift = next((t for t, m in neg if m <= -PRESENT_D * 2), None)
        quiet_after = next((t for t, v in d5 if lift is not None and t > lift and peak(v) < PRESENT_D), None)
        out.append("  first mode-5 dump with a node <= -24 (finger gone from a baseline that holds it): %s s; first quiet dump"
                   " after it (all |d| < 12): %s s" % (fmt(lift, 2), fmt(quiet_after, 2)))
        for lab, w in (("hold", (0.4, (lift or 3.5) - 0.3)), ("lift", ((lift or 3.5) - 0.05, (quiet_after or 4.5) - 0.01)),
                       ("after", ((quiet_after or 4.5) + 0.5, 24.0))):
            v1 = [v for t, v in d1 if w[0] <= t <= w[1]]
            v5 = [v for t, v in d5 if w[0] <= t <= w[1]]
            if not v1:
                continue
            zero_rows = "".join("Z" if v5 and all(v[r * 8 + c] == 0 for v in v5 for c in range(8)) else "." for r in range(13))
            out.append("  %-5s %.2f-%.2f s: mode 1 T1 node median %.0f (sd %.1f), all-node mean %.1f; mode 5 peak median %s,"
                       " min %s, rows zero in every dump %s; n %d/%d" % (
                           lab, w[0], w[1], statistics.median(v[t1] for v in v1),
                           statistics.pstdev(v[t1] for v in v1) if len(v1) > 1 else 0,
                           statistics.fmean(sum(v) / 104 for v in v1), fmt(med(peak(v) for v in v5), 0),
                           fmt(min((min(v) for v in v5), default=None), 0), zero_rows, len(v1), len(v5)))
        sn = snapshots(run)
        hi = next((t for t, v in d1 if t > 2.0 and v[t1] >= 250), None)
        back = next((t for t, v in d5 if hi is not None and t > hi and peak(v) < PRESENT_D), None)
        out.append("  lift by mode 1 (T1 node raw >= 250, finger gone, calibration code still the finger's): %s s; first mode-5"
                   " dump with every |d| < 12 after it: %s s; largest gap between dumps in between: %s s" % (
                       fmt(hi, 2), fmt(back, 2),
                       fmt(max((b2 - a2 for a2, b2 in zip([t for _, t, _ in rec], [t for _, t, _ in rec][1:])
                                if hi is not None and back is not None and hi <= a2 <= back), default=None), 2)))
        if len(sn) >= 2 and hi is not None and back is not None:
            b0, b1 = sn[0][1], sn[-1][1]
            changed = [i for i in range(104) if b0[i] != b1[i]]
            parts = []
            for i in changed:
                lo_v = [v[i] for t, v in d1 if hi <= t < back]
                hi_v = [v[i] for t, v in d1 if back + 0.5 <= t <= back + 10]
                if lo_v and hi_v:
                    m0, m1 = statistics.median(lo_v), statistics.median(hi_v)
                    parts.append("node %d code %d->%d raw %.0f->%.0f (%+.0f per code step%s)" % (
                        i, b0[i], b1[i], m0, m1, (m0 - m1) / (b0[i] - b1[i]), ", saturated" if m0 >= 250 else ""))
            out.append("  nodes whose calibration code changed between the snapshots, raw without finger at the old code"
                       " (lift window) and at the new code: " + ("; ".join(parts) or "none"))
        for ns, b in sn:
            near = [t1 - 8, t1 - 1, t1, t1 + 1, t1 + 8]
            out.append("  mode-4 snapshot at %.2f s: comp_map T1 node %d, neighbours up/left/right/down %s, all-node mean %.2f,"
                       " AFE bytes %s" % ((ns - t0) / 1e9, b[t1], [b[i] for i in near if i != t1],
                                          sum(b[:104]) / 104, b[104:115].hex()))
    others = []
    for name, run in session["runs"].items():
        if name.startswith("F15-") or not run["file"]:
            continue
        for ns, b in snapshots(run):
            others.append(b[t1])
    if others:
        out.append("  comparison: comp_map at the T1 node in the %d end snapshots of the other record-15 runs: %s" % (
            len(others), sorted(set(others))))
    out.append("")


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--session", required=True)
    a = ap.parse_args(argv)
    session = sf2.load_session(a.session)
    out = ["session %s" % os.path.basename(os.path.normpath(a.session)),
           "accepted runs: %s" % " ".join("%s=%s" % (k, v["name"]) for k, v in sorted(session["accepted"].items())), ""]
    identity(session, out)
    double_taps(session, out)
    for item in ("F03", "F11"):
        extended(session, item, out)
    hold_rows(session, out)
    tremor(session, out)
    drag_section(session, out)
    multi(session, out)
    rest_circles(session, out)
    reset_hold(session, out)
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main())

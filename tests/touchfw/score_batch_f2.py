import argparse
import hashlib
import json
import os
import re
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "..", "tools", "touchfw", "re", "emu"))
import check_pilot as cp
import detect_model as dm
import score_batch_f as sf
import score_batch_i as si
import score_batch_u as su

TQ_NS = 9_080_000
STEP_LO_NS, STEP_HI_NS = -8_000_000, 30_000_000
DROPOUT_NS = 400_000_000
FALL_TO_D_NS = 10_000_000
WRAP = 1 << 32
GRID_X, GRID_Y = 60.0, 480.0 / 13
CORNER_X, CORNER_Y = 15.0, 9.0
AMP_REF_NS = 300_000_000
AMP_FALL = 0.25
AMP_SHARE = 0.60
REAL_BEFORE = 3
THR_BAND = (37, 46)
THR_SHARE = 0.80
TRK_ON, TRK_OFF = 150, 1200
F1_3_MARGIN = 0.20
F1_3_T1, F1_3_T4 = 0, 3
COUNTER_CHECK_NS = 1.5 * TQ_NS
NO_FIT = "; v6 names no fit data for this entry (basis: plan 5.2), so a miss is a plain miss"
RECORD15 = ("15", "415")
MODE0 = ("0", "0t")
SIGNAL_IDS = ("P-F1-1b", "P-F1-2b", "P-F1-3", "P-F3-1", "P-F3-2", "P-F3-3", "P-F3-4", "P-F3-5", "P-F3-6",
              "P-F3-7", "P-F3-8")
SIM_IDS = ("SIM-F-1", "SIM-F-2", "SIM-F-3", "SIM-F-4", "SIM-F-5")


def sha256(path):
    with open(path, "rb") as fh:
        return hashlib.sha256(fh.read()).hexdigest()


def accepted_runs(session):
    out = {}
    with open(os.path.join(session, "summary.txt")) as fh:
        for line in fh:
            f = line.split()
            if not f or not re.match(r"^[FS]\d+$", f[0]):
                continue
            ok = [r for r, v in re.findall(r"([FS]\d+-\d{6}) (\w+)", line) if v == "pass"]
            if ok:
                out[f[0]] = ok[-1]
    return out


def end_index(rows):
    return next((i for i, f in enumerate(rows) if f[0] == "T" and len(f) > 3 and f[3] == "end"), None)


def load_run(path):
    name = os.path.basename(os.path.normpath(path))
    run = {"name": name, "item": name.split("-")[0], "path": path, "sched": None, "rows": [], "full": [],
           "file": None}
    recs = [(n, it) for n, it in enumerate(cp.items(path), 1) if it[0] == "record"]
    if recs:
        n, it = recs[-1]
        fn = os.path.join(path, "out", "%d-%d.txt" % (n, cp.last_try(path, n)))
        full = cp.lines_of(fn) or []
        end = end_index(full)
        run.update(sched=it[1], full=full, rows=full if end is None else full[: end + 1], file=fn, end=end)
    return run


def load_session(session):
    root = os.path.join(session, "runs")
    runs = {d: load_run(os.path.join(root, d)) for d in sorted(os.listdir(root))
            if os.path.isdir(os.path.join(root, d))}
    acc = accepted_runs(session)
    return {"runs": runs, "accepted": {k: runs[v] for k, v in acc.items() if v in runs}}


def d_bytes(f):
    try:
        return bytes.fromhex(f[3])
    except (IndexError, ValueError):
        return b""


def d_points(f):
    b = d_bytes(f)
    return b[5] & 0x7F if len(b) > 5 else 0


class Read:
    def __init__(self, row, f, fall):
        b = d_bytes(f)
        self.row, self.t, self.b = row, int(f[1]), b
        self.ok = len(b) >= 11
        self.points = b[5] & 0x7F if len(b) > 5 else 0
        self.status = (b[0] & 0x0F) >> 1 if b else 0
        self.x = (b[1] << 4) | (b[3] >> 4) if len(b) > 3 else 0
        self.y = (b[2] << 4) | (b[3] & 0x0F) if len(b) > 3 else 0
        self.amp = b[4] if len(b) > 4 else 0
        self.check = b[6] if len(b) > 6 else None
        tail = 7 + 5 * (self.points - 1) + 3
        self.thr = b[tail] if self.points >= 1 and len(b) > tail else None
        self.pressed = self.points > 0 and self.status == 3
        self.ev0 = self.points >= 1 and self.status == 0
        self.c0 = self.points == 0
        self.palm = bool(b) and b[0] == 0xAB and self.points == 0
        self.fall_row, self.fall = fall if fall else (row, None)
        self.ctr, self.torn = None, False


def reads_of(rows):
    out, fall = [], None
    for i, f in enumerate(rows):
        if f[0] == "F":
            fall = (i, int(f[1]))
        elif f[0] == "D":
            r = Read(i, f, fall)
            fall = None
            for g in rows[i + 1:]:
                if g[0] in ("F", "D"):
                    break
                if g[0] == "C":
                    r.ctr, r.torn = int(g[3]), g[4] != "ok"
                    break
            out.append(r)
    return out


def bad_rows(rows):
    bad = set()
    for i, f in enumerate(rows):
        if f[0] == "F":
            nxt = next((g for g in rows[i + 1:] if g[0] in ("F", "D")), None)
            if nxt is None or nxt[0] != "D" or int(nxt[1]) - int(f[1]) > FALL_TO_D_NS:
                bad.add(i)
        elif f[0] == "D":
            b = d_bytes(f)
            if len(b) < 7 or b[6] != 0xAB or (b[0] == 0xAB and b[5] & 0x7F == 0):
                bad.add(i)
        elif f[0] in ("E", "CE", "X"):
            bad.add(i)
        elif f[0] == "C" and (len(f) < 5 or f[4] != "ok"):
            bad.add(i)
    return bad


def step_rule(dc, dt):
    def inside(s):
        return s >= 1 and (s - 1) * TQ_NS + STEP_LO_NS <= dt <= (s - 1) * TQ_NS + STEP_HI_NS
    if inside(dc):
        return dc
    hits = [s for s in (dc - 1, dc + 1) if inside(s)]
    return hits[0] if len(hits) == 1 else None


def steps_of(reads):
    out = [None]
    for a, b in zip(reads, reads[1:]):
        if a.ctr is None or b.ctr is None or a.torn or b.torn or a.fall is None or b.fall is None:
            out.append(None)
        else:
            out.append(step_rule((b.ctr - a.ctr) % WRAP, b.fall - a.fall))
    return out


def contacts_of(reads):
    out, cur = [], []
    for k, r in enumerate(reads):
        if r.pressed and r.points == 1:
            cur.append(k)
        else:
            if cur:
                out.append(cur)
            cur = []
    if cur:
        out.append(cur)
    return out


def span_steps(steps, a, b):
    part = steps[a + 1:b + 1]
    return None if any(s is None for s in part) else sum(part)


def corner_at(x, y):
    return any(abs(x - GRID_X * i) <= CORNER_X for i in range(1, 8)) and any(
        abs(y - GRID_Y * j) <= CORNER_Y for j in range(1, 13))


def unwrap(values):
    out, prev = [], None
    for v in values:
        if prev is None:
            u = v
        else:
            d = (v - prev) % 256
            u = prev + (d - 256 if d > 127 else d)
        out.append(u)
        prev = u
    return out


class F3:
    def __init__(self, rows):
        self.rows = rows
        self.reads = reads_of(rows)
        self.steps = steps_of(self.reads)
        self.bad = bad_rows(rows)
        self.contacts = contacts_of(self.reads)
        self.contact_of = {k: n for n, c in enumerate(self.contacts) for k in c}
        self.dropouts = self.find_dropouts()

    def lo_row(self, k):
        return self.reads[k].fall_row

    def hi_row(self, k):
        return self.reads[k + 1].fall_row if k + 1 < len(self.reads) else len(self.rows)

    def excluded(self, first, last):
        lo, hi = self.lo_row(first), self.hi_row(last)
        return any(lo <= i < hi for i in self.bad)

    def find_dropouts(self):
        out = []
        for i, r in enumerate(self.reads):
            if not r.ev0:
                continue
            back = next((j for j in range(i + 1, len(self.reads)) if self.reads[j].pressed), None)
            if back is None or self.reads[back].t - r.t >= DROPOUT_NS:
                continue
            c = self.contacts[self.contact_of[i - 1]] if i >= 1 and (i - 1) in self.contact_of else None
            first = c[0] if c else i
            slot = self.reads[i - 1] if i >= 1 and self.reads[i - 1].pressed else r
            at_down = bool(c) and all((self.reads[k].x, self.reads[k].y) == (self.reads[c[0]].x, self.reads[c[0]].y)
                                      for k in c)
            ret = self.reads[back]
            d = abs(ret.x - slot.x) + abs(ret.y - slot.y)
            c0 = [k for k in range(i + 1, back) if self.reads[k].c0]
            out.append({"i": i, "back": back, "contact": c, "step": span_steps(self.steps, i, back),
                        "c0": c0, "c0_step": span_steps(self.steps, i, c0[0]) if c0 else None,
                        "excluded": self.excluded(first, back), "d": d, "at_down": at_down,
                        "matched": d < (TRK_ON if at_down else TRK_OFF),
                        "corner": corner_at((slot.x + ret.x) / 2, (slot.y + ret.y) / 2)})
        return out

    def counter_check(self):
        n = bad = 0
        for c in self.contacts:
            for a, b in zip(c, c[1:]):
                ra, rb = self.reads[a], self.reads[b]
                if None in (ra.ctr, rb.ctr, ra.fall, rb.fall) or ra.torn or rb.torn:
                    continue
                if rb.fall - ra.fall <= COUNTER_CHECK_NS:
                    n += 1
                    bad += (rb.ctr - ra.ctr) % WRAP != 1
        return n, bad


def outcome_all(resolved, violations):
    if violations:
        return "miss"
    return "hit" if resolved else "not measured"


def band(x, lo, hi):
    return "hit" if lo <= x <= hi else "miss"


def step_detail(a, k):
    r0, r1 = a.reads[k - 1], a.reads[k]
    if None in (r0.ctr, r1.ctr, r0.fall, r1.fall) or r0.torn or r1.torn:
        return None, None
    return (r1.ctr - r0.ctr) % WRAP, (r1.fall - r0.fall) / 1e6


def dt_range(xs):
    return "%.2f-%.2f ms" % (min(xs), max(xs)) if xs else "none"


def f3_1(a):
    excl = res = unres = 0
    viol, by_window, big_unres = [], [], []
    for c in a.contacts:
        if a.excluded(c[0], c[-1]):
            excl += 1
            continue
        for k in c[1:]:
            s = a.steps[k]
            dc, dt = step_detail(a, k)
            if s is None:
                unres += 1
                if dc is not None and dc > 3:
                    big_unres.append((dc, dt))
            else:
                res += 1
                if s > 3:
                    viol.append(s)
                    if dc is not None and dc <= 3:
                        by_window.append((dc, dt))
    hist = sorted((s, viol.count(s)) for s in set(viol))
    dcs, per = dc_inside(a)
    w3 = (2 * TQ_NS + STEP_HI_NS) / 1e6
    return ("%d contacts, %d excluded by the host-miss/palm rule; %d resolved steps inside contacts, %d unresolved; "
            "steps above 3: %d %s; of them with counter difference <= 3 and dt above the step-3 window (<= %.2f ms): "
            "%d (dt %s), an artefact of the frozen 9.08 ms window for touched frames of median %.2f ms per counter "
            "step; the real contradiction: %d unresolved steps with counter difference above 3 %s (dt %s); post hoc, "
            "not counting: counter difference alone above 3 in %d of %d" % (
                len(a.contacts), excl, res, unres, len(viol), hist, w3, len(by_window),
                dt_range([dt for _, dt in by_window]), statistics.median(per) if per else float("nan"),
                len(big_unres), sorted({dc for dc, _ in big_unres}), dt_range([dt for _, dt in big_unres]),
                sum(d > 3 for d in dcs), len(dcs)),
            outcome_all(res, viol))


def dc_inside(a):
    dcs, per = [], []
    for c in a.contacts:
        if a.excluded(c[0], c[-1]):
            continue
        for k in c[1:]:
            r0, r1 = a.reads[k - 1], a.reads[k]
            if None in (r0.ctr, r1.ctr, r0.fall, r1.fall) or r0.torn or r1.torn:
                continue
            dc = (r1.ctr - r0.ctr) % WRAP
            dcs.append(dc)
            if dc:
                per.append((r1.fall - r0.fall) / 1e6 / dc)
    return dcs, per


def f3_2(a):
    n = excl = short = unres = 0
    ok, viol = 0, []
    for i, r in enumerate(a.reads):
        if not r.ev0:
            continue
        n += 1
        if i < 2 or (i - 1) not in a.contact_of or a.contact_of.get(i - 2) != a.contact_of[i - 1]:
            short += 1
            continue
        c = a.contacts[a.contact_of[i - 1]]
        if a.excluded(c[0], i):
            excl += 1
            continue
        s1, s2 = a.steps[i], a.steps[i - 1]
        if s1 is None or s2 is None:
            unres += 1
            continue
        if s1 == 1 and s2 == 3:
            ok += 1
        else:
            viol.append((s2, s1))
    hist = sorted((v, viol.count(v)) for v in set(viol))
    return ("%d event-0 reads; %d without two pressed single-touch reads of one contact before them (not testable); "
            "%d excluded; %d unresolved; %d match (3, 1); violations (step before, step to the event-0 read): %d %s" % (
                n, short, excl, unres, ok, len(viol), hist), outcome_all(ok + len(viol), viol), short)


def f3_3(a):
    with_c0 = [d for d in a.dropouts if d["c0"]]
    excl = sum(d["excluded"] for d in with_c0)
    use = [d for d in with_c0 if not d["excluded"]]
    unres = sum(d["c0_step"] is None for d in use)
    vals = [d["c0_step"] for d in use if d["c0_step"] is not None]
    viol = [v for v in vals if v < 2]
    hist = sorted((v, vals.count(v)) for v in set(vals))
    meas = "%d dropouts, %d with a count-0 read (%d excluded, %d unresolved); step event-0 -> first count-0: %s" % (
        len(a.dropouts), len(with_c0), excl, unres, hist)
    return meas, outcome_all(len(vals), viol)


def dropout_classes(a):
    use = [d for d in a.dropouts if not d["excluded"]]
    res = [d for d in use if d["step"] is not None]
    return use, res


def f3_4_5_6(a):
    use, res = dropout_classes(a)
    excl = len(a.dropouts) - len(use)
    unres = len(use) - len(res)
    hist = sorted((s, sum(d["step"] == s for d in res)) for s in {d["step"] for d in res})
    low = [d for d in res if d["step"] <= 3]
    hidden = [d for d in low if d["matched"]]
    amb = [d for d in res if d["step"] >= 4 and not d["c0"]]
    n2 = sum(d["step"] == 2 for d in low)
    n3 = sum(d["step"] == 3 for d in low)
    n1 = sum(d["step"] == 1 for d in low)
    dcs = [(a.reads[d["back"]].ctr - a.reads[d["i"]].ctr) % WRAP for d in use
           if a.reads[d["back"]].ctr is not None and a.reads[d["i"]].ctr is not None]
    base = ("%d dropouts, %d excluded, %d unresolved, %d resolved; step event-0 -> next pressed %s (post hoc, not "
            "counting: counter difference alone %s)" % (len(a.dropouts), excl, unres, len(res), hist, dcs))
    out = {}
    if res:
        s4 = len(hidden) / len(res)
        out["P-F3-4"] = ("%s; step <= 3: %d, of them matched by trk_rule %d (at touch-down %d), with a count-0 read %d; "
                         "share %.3f" % (base, len(low), len(hidden), sum(d["at_down"] for d in low),
                                         sum(bool(d["c0"]) for d in low), s4), band(s4, 0.37, 0.68))
        s5 = len(amb) / len(res)
        out["P-F3-5"] = ("%s; step >= 4 without a count-0 read: %d; share %.3f" % (base, len(amb), s5),
                         "hit" if s5 <= 0.12 else "miss")
    else:
        out["P-F3-4"] = (base, "not measured")
        out["P-F3-5"] = (base, "not measured")
    if n2 + n3:
        s6 = n3 / (n2 + n3)
        out["P-F3-6"] = ("step <= 3: %d (step 1: %d, step 2: %d, step 3: %d); n3 / (n2 + n3) %.3f; post hoc, not "
                         "counting: n3 / all step <= 3 %.3f, matched only n3 / (n2 + n3) %s" % (
                             len(low), n1, n2, n3, s6, n3 / len(low), matched_ratio(hidden)),
                         band(s6, 0.15, 0.50))
    else:
        out["P-F3-6"] = ("step <= 3: %d, none with step 2 or 3" % len(low), "not measured")
    return out


def matched_ratio(ds):
    n2 = sum(d["step"] == 2 for d in ds)
    n3 = sum(d["step"] == 3 for d in ds)
    return "%.3f" % (n3 / (n2 + n3)) if n2 + n3 else "none"


def real_before(a, d):
    c = d["contact"]
    if not c or c[-1] != d["i"] - 1:
        return None, None
    real = c[:-1]
    if len(real) < REAL_BEFORE:
        return None, None
    return real, real[-REAL_BEFORE:]


def f3_7(a):
    corner = [d for d in a.dropouts if d["corner"]]
    falls, none = [], 0
    alt = []
    for d in corner:
        real, last = real_before(a, d)
        if real is None:
            none += 1
            continue
        u = dict(zip(real, unwrap([a.reads[k].amp for k in real])))
        t0 = a.reads[last[0]].t
        ref = [u[k] for k in real if t0 - AMP_REF_NS <= a.reads[k].t < t0]
        if not ref or statistics.median(ref) <= 0:
            none += 1
            continue
        med = statistics.median(ref)
        falls.append(1 - statistics.fmean(u[k] for k in last) / med)
        alt.append(1 - u[last[-1]] / med)
    meas = ("%d dropouts, %d at a four-node corner (midpoint of slot and return within +-%.0f x +-%.0f units of a "
            "node-grid intersection: proxy, not frozen), %d of them without 3 real reports or a 300 ms reference" % (
                len(a.dropouts), len(corner), CORNER_X, CORNER_Y, none))
    if not falls:
        return meas, "not measured"
    share = sum(f >= AMP_FALL for f in falls) / len(falls)
    alt_share = sum(f >= AMP_FALL for f in alt) / len(alt)
    meas += ("; mean of the last 3 real reports falls by >= 25 %% in %d of %d (share %.3f), falls %s; post hoc, not "
             "counting: last real report alone %.3f" % (sum(f >= AMP_FALL for f in falls), len(falls), share,
                                                        " ".join("%.2f" % f for f in falls), alt_share))
    return meas, "hit" if share >= AMP_SHARE else "miss"


def f3_8(a):
    n = none = inside = anyin = 0
    seen, fails = [], []
    for d in a.dropouts:
        real, last = real_before(a, d)
        if real is None or any(a.reads[k].thr is None for k in last):
            none += 1
            continue
        n += 1
        v = [a.reads[k].thr for k in last]
        seen += v
        ok = [THR_BAND[0] <= x <= THR_BAND[1] for x in v]
        inside += all(ok)
        anyin += any(ok)
        if not all(ok):
            r = a.reads[d["i"]]
            fails.append("event-0 read at record row %s (counter %s): %s" % (
                r.fall_row + 1 if r.fall_row is not None else "?", r.ctr, v))
    hist = sorted((x, seen.count(x)) for x in set(seen))
    meas = "%d dropouts, %d without 3 real reports" % (len(a.dropouts), none)
    if not n:
        return meas, "not measured"
    share = inside / n
    meas += ("; all 3 detect_thr in %d..%d before %d of %d (share %.3f); values %s; dropouts outside the band: %s; "
             "post hoc, not counting: at least one of 3 in the band %.3f" % (
                 THR_BAND[0], THR_BAND[1], inside, n, share, hist, "; ".join(fails) or "none", anyin / n))
    return meas, "hit" if share >= THR_SHARE else "miss"


def f3_entries(run):
    if run is None or run["sched"] != "0":
        why = "no F03 run" if run is None else "F03 is not a 'record 0' run (counter after every report)"
        return {e: (why, "not measured") for e in SIGNAL_IDS if e.startswith("P-F3")}, None
    a = F3(run["rows"])
    out = {"P-F3-1": f3_1(a)}
    m, o, _ = f3_2(a)
    out["P-F3-2"] = (m, o)
    out["P-F3-3"] = f3_3(a)
    out.update(f3_4_5_6(a))
    out["P-F3-7"] = f3_7(a)
    out["P-F3-8"] = f3_8(a)
    n, bad = a.counter_check()
    note = ("%s: %d reads, %d pressed, %d event-0, %d count-0, %d palm; counter check (plan-signal.md appendix D, not "
            "in the frozen file): %d of %d consecutive contact reads <= %.1f ms apart differ by other than 1" % (
                run["name"], len(a.reads), sum(r.pressed for r in a.reads), sum(r.ev0 for r in a.reads),
                sum(r.c0 for r in a.reads), sum(r.palm for r in a.reads), bad, n, COUNTER_CHECK_NS / 1e6))
    return out, note


def mode5(rows):
    t0, out = None, []
    for f in rows:
        if f[0] == "T" and len(f) > 3 and f[3] == "start":
            t0 = int(f[1])
        elif t0 is not None and f[0] == "P" and len(f) >= 8 and f[1] == "5" and f[6] == "270":
            b = bytes.fromhex(f[7])
            if len(b) == 270:
                v = [dm.s16(b[i] | b[104 + i] << 8) for i in range(104)]
                out.append(((int(f[2]) - t0) / 1e9, v, b[211]))
    return out


def candidates(v, thr, cfg):
    m = [v[r * 8:(r + 1) * 8] for r in range(13)]
    comp = [[0] * 8 for _ in range(13)]
    st = dm.State()
    dm.detect_core(m, comp, thr, 0, cfg, st, True)
    return st.cand_count


def f1_3(run, image):
    if run is None:
        return "no F04 run", "not measured"
    if image is None:
        return "no image S given (--image)", "not measured"
    with open(image, "rb") as fh:
        cfg = dm.Cfg(fh.read())
    d5 = mode5(run["rows"])
    pools, parts, by_target = {"centre": [], "corner": []}, [], {}
    for k in range(sf.HOLDS):
        w = sf.hold_window(k)
        h = [(v, thr) for t, v, thr in d5 if w[0] <= t <= w[1]]
        if not h:
            parts.append("hold %d: no mode-5 dump" % (k + 1))
            continue
        none = sum(candidates(v, thr, cfg) == 0 for v, thr in h)
        if k in (F1_3_T1, F1_3_T4):
            by_target[k] = none / len(h)
        cs = [c for c in (sf.centroid(v) for v, _ in h) if c is not None]
        if len(cs) < sf.SHARE15 * len(h):
            parts.append("hold %d: centroid in %d of %d dumps, below 70 %%, not counted" % (k + 1, len(cs), len(h)))
            continue
        x, y = statistics.median(c[0] for c in cs), statistics.median(c[1] for c in cs)
        cls = "corner" if corner_at(x, y) else sf.classify(x, y)
        parts.append("hold %d: centroid %.0f,%.0f, %s, %d of %d dumps without a candidate, detect_thr %s" % (
            k + 1, x, y, {"corner": "four-node corner", "centre": "node centre", "boundary": "column boundary",
                          None: "no class"}[cls], none, len(h), sorted(set(thr for _, thr in h))))
        if cls in pools:
            pools[cls].append((none, len(h)))
    parts.append("T1 class = node centre (v6 hold class), T4 class = median centroid within +-%.0f x +-%.0f units of "
                 "a node-grid intersection (proxy, not frozen)" % (CORNER_X, CORNER_Y))
    if len(by_target) == 2:
        parts.append("non-evidence figure, not an outcome: holds 1 and 4 by planned target T4 - T1 %+.3f" % (
            by_target[F1_3_T4] - by_target[F1_3_T1]))
    meas = "; ".join(parts) + "; image sha256 %s..." % sha256(image)[:12]
    missing = [n for n, cls in (("T1", "centre"), ("T4", "corner")) if not pools[cls]]
    if missing:
        return meas + "; no %s-class hold by measured centroid" % " or ".join(missing), "not measured"
    share = {cls: sum(a for a, _ in p) / sum(b for _, b in p) for cls, p in pools.items()}
    diff = share["corner"] - share["centre"]
    return (meas + "; T1 class share %.3f, T4 class share %.3f, T4 - T1 %+.3f" % (share["centre"], share["corner"], diff),
            "hit" if diff >= F1_3_MARGIN - 1e-12 else "miss")


def f1_12(session):
    light, firm = session["accepted"].get("F04"), session["accepted"].get("F07")
    if light is None or firm is None or not light["file"] or not firm["file"]:
        return {"P-F1-1b": ("F04 or F07 missing", "not measured"), "P-F1-2b": ("F04 or F07 missing", "not measured")}
    hl, hf = sf.holds(light["file"]), sf.holds(firm["file"])
    return {"P-F1-1b": sf.f1_1(hf), "P-F1-2b": sf.f1_2(hl, hf)}


def ms(a, b):
    return (int(b) - int(a)) / 1e6


def sim_f1(session, e):
    lo, hi = e["tolerance_ms"]
    meas, out = [], {}
    for item in ("F05", "F06"):
        run = session["accepted"].get(item)
        if run is None or run["sched"] not in MODE0:
            out[item] = "miss (item missing)"
            continue
        rows = run["rows"]
        ds = [i for i, f in enumerate(rows) if f[0] == "D"]
        vals = []
        for i, f in enumerate(rows):
            if f[0] != "R":
                continue
            prev = next((j for j in reversed(ds) if j < i), None)
            nxt = next((j for j in ds if j > i), None)
            if prev is None or nxt is None or not d_points(rows[prev]) or not d_points(rows[nxt]):
                continue
            fl = next((g for g in rows[i + 1:nxt] if g[0] == "F"), None)
            if fl is not None:
                vals.append(ms(f[1], fl[1]))
        if not vals:
            meas.append("%s no R line by the definition" % item)
            out[item] = "miss (no lines)"
            continue
        med = statistics.median(vals)
        meas.append("%s median %.3f ms (%s)" % (item, med, su.stats(vals)))
        out[item] = band(med, lo, hi)
    return "; ".join(meas), out


def sim_f2(session):
    meas, out = [], {}
    for item in ("F04", "F07", "F15"):
        run = session["accepted"].get(item)
        if run is None or run["sched"] not in RECORD15:
            out[item] = "miss (item missing)"
            continue
        rows = run["rows"]
        d = si.dumps(rows)
        steps, after_m = [], 0
        no_c = sum(c is None for _, _, c in d)
        for (ia, _, ca), (ib, _, cb) in zip(d, d[1:]):
            if ca is None or cb is None:
                continue
            if any(f[0] == "M" for f in rows[ia:ib]):
                after_m += 1
            else:
                steps.append(int(cb[3]) - int(ca[3]))
        hist = sorted((s, steps.count(s)) for s in set(steps))
        p4 = sum(1 for f in rows if f[0] == "P" and len(f) > 1 and f[1] == "4" and si.whole(f))
        meas.append("%s %d dumps, steps %s, across an M line %d (not scored), without a counter %d, end P 4 snapshots "
                    "excluded from the dump-step count together with the step into them %d" % (
                        item, len(d), hist, after_m, no_c, p4))
        out[item] = "hit" if steps and set(steps) == {3} and not no_c else "miss"
    return "; ".join(meas), out


def p_lines_framing(runs, e):
    lo, hi = e["tolerance_ms"]
    lines = [f for r in runs for f in r["rows"] if f[0] == "P" and len(f) > 1 and f[1] in "145"]
    torn = sum(not si.whole(f) for f in lines)
    lines = [f for f in lines if si.whole(f)]
    missing = sum(f[5] == "0" for f in lines) + torn
    vals = [ms(f[4], f[5]) for f in lines if f[5] != "0"]
    outside = sum(not lo <= v <= hi for v in vals)
    shifts = [si.end_shift(r["rows"]) for r in runs]
    shifted = sum(s not in (None, "0") for s in shifts)
    no_end = sum(s is None for s in shifts)
    vshift = sum(1 for r in runs for f in r["rows"] if f[0] == "V" and len(f) > 2 and f[2] == "shift1")
    p0 = sum(1 for r in runs for f in r["rows"] if f[0] == "P" and len(f) > 1 and f[1] == "0")
    meas = ("%d runs, %d P lines, read_end -> F %s, missing %d, outside %d; framing: end lines with shift1 > 0 %d, "
            "without an end line %d, V shift1 %d, P 0 %d" % (
                len(runs), len(lines), su.stats(vals) if vals else "none", missing, outside, shifted, no_end, vshift,
                p0))
    ok = lines and not missing and not outside and not shifted and not no_end and not vshift and not p0
    return meas, "hit" if ok else "miss"


def sim_f3(session, e):
    every = [r for r in session["runs"].values() if r["sched"] in RECORD15]
    acc = [r for r in session["accepted"].values() if r["sched"] in RECORD15]
    m1, o1 = p_lines_framing(every, e)
    m2, o2 = p_lines_framing(acc, e)
    return "every run (%s): %s; accepted runs only: %s (%s)" % (
        " ".join(r["name"] for r in every), m1, m2, o2), {"S2": o1}


def snapshot_time(rows, k, e):
    fl = next((f for f in reversed(rows[:k]) if f[0] == "F"), None)
    r = next((f for f in rows[k + 1:] if f[0] == "R"), None)
    p = next((i for i in range(k + 1, len(rows)) if rows[i][0] == "P"), None)
    counter = None
    if p is not None and rows[p][1] == "4" and si.whole(rows[p]):
        for f in rows[p + 1:]:
            if f[0] == "P":
                break
            if f[0] == "C":
                counter = int(f[3])
                break
    if fl is None or r is None:
        return "no F before or R after K d10c", "miss"
    val, k_after = ms(fl[1], r[1]), ms(fl[1], rows[k][1])
    if counter is None:
        return "%.3f ms, no counter after the P 4 line" % val, "miss"
    iv = e["tolerance_ms_odd"] if counter % 2 else e["tolerance_ms"]
    meas = "%.3f ms (K d10c %.3f ms after that F, counter %d %s, interval [%g, %g])" % (
        val, k_after, counter, "odd" if counter % 2 else "even", iv[0], iv[1])
    if k_after > iv[0]:
        return meas, "reported, not scored (late K d10c)"
    return meas, band(val, iv[0], iv[1])


def sim_f4(session, e):
    run = session["accepted"].get("F15")
    if run is None or run["sched"] != "415":
        return "no F15 record 415 run", {"bytes": "not measured", "start": "not measured", "end": "not measured"}
    rows = run["rows"]
    p4 = [su.hb(f) for f in rows if f[0] == "P" and f[1] == "4" and si.whole(f)]
    good = sum(si.snapshot_fixed(b) for b in p4)
    out = {"bytes": "hit" if p4 and good == len(p4) else "miss"}
    meas = ["%d of %d P 4 lines with the fixed bytes" % (good, len(p4))]
    ks = [i for i, f in enumerate(rows) if f[0] == "K" and len(f) > 3 and f[2] == "d10c" and f[3] == "sent"]
    for name, k in (("start", ks[0] if ks else None), ("end", ks[-1] if len(ks) > 1 else None)):
        if k is None:
            meas.append("%s: no K d10c" % name)
            out[name] = "miss"
            continue
        m, o = snapshot_time(rows, k, e)
        meas.append("%s: %s" % (name, m))
        out[name] = o
    return "; ".join(meas), out


def post_reset_after(rows, start):
    z = False
    for f in rows[start:]:
        if f[0] == "Z":
            z = True
        elif f[0] == "D" and z:
            return f
    return None


def sim_f5(session):
    every = list(session["runs"].values())
    ds = [f for r in every for f in su.post_reset_d(r["path"])]
    d56 = sorted({f[3][10:14] for f in ds})
    out = {"(a) S2+RK": "hit" if ds and d56 == ["00ab"] else "miss"}
    meas = ["(a) %d post-reset D lines in %d runs, bytes 5-6 %s" % (len(ds), len(every), d56)]
    nb, bad_b, parts = 0, [], []
    for r in every:
        if r["sched"] not in MODE0 or r["end"] is None:
            continue
        d = [f for f in r["rows"] if f[0] == "D"]
        if not any(d_points(f) for f in d):
            continue
        post = post_reset_after(r["full"], r["end"] + 1)
        nb += 1
        last, nxt = d[-1][3][2:10], post[3][2:10] if post else None
        parts.append("%s %s->%s" % (r["name"], last, nxt))
        if nxt != last:
            bad_b.append(r["name"])
    out["(b) report buffer"] = "not measured" if not nb else ("miss" if bad_b else "hit")
    meas.append("(b) %d mode-0 runs with points, last D bytes 1-4 -> next post-reset: %s; unequal %d" % (
        nb, " ".join(parts), len(bad_b)))
    nc, bad_c, parts = 0, [], []
    for r in every:
        if r["sched"] not in RECORD15 or r["end"] is None:
            continue
        start = post_reset_after(r["full"], 0)
        rest = post_reset_after(r["full"], r["end"] + 1)
        nc += 1
        a, b = (start[3][2:10] if start else None), (rest[3][2:10] if rest else None)
        parts.append("%s %s/%s" % (r["name"], a, b))
        if a is None or a != b:
            bad_c.append(r["name"])
    out["(c) RK"] = "not measured" if not nc else ("miss" if bad_c else "hit")
    meas.append("(c) %d record 15/415 runs, start/restore bytes 1-4: %s; unequal %d" % (nc, " ".join(parts), len(bad_c)))
    return "; ".join(meas), out


def fmt(o):
    if isinstance(o, dict):
        return "; ".join("%s: %s" % kv for kv in o.items())
    return o


def score(session, signal, sim, image):
    res = []
    ids = {x["id"] for x in signal["entries"]}
    sig = f1_12(session)
    sig["P-F1-3"] = f1_3(session["accepted"].get("F04"), image)
    f3, note = f3_entries(session["accepted"].get("F03"))
    sig.update(f3)
    for eid in SIGNAL_IDS:
        meas, o = sig[eid]
        if eid in ("P-F3-4", "P-F3-5", "P-F3-6"):
            meas += NO_FIT
        res.append((eid, meas, o if eid in ids else "not in the signal file"))
    if note:
        res.append(("F03 note", note, "reported"))
    se = {x["id"]: x for x in sim["entries"]}
    res.append(("SIM-F-1",) + sim_f1(session, se["SIM-F-1"]))
    res.append(("SIM-F-2",) + sim_f2(session))
    res.append(("SIM-F-3",) + sim_f3(session, se["SIM-F-3"]))
    res.append(("SIM-F-4",) + sim_f4(session, se["SIM-F-4"]))
    res.append(("SIM-F-5",) + sim_f5(session))
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("session")
    ap.add_argument("--signal", required=True)
    ap.add_argument("--sim", required=True)
    ap.add_argument("--image")
    ap.add_argument("--json")
    a = ap.parse_args()
    with open(a.signal) as fh:
        signal = json.load(fh)
    with open(a.sim) as fh:
        sim = json.load(fh)
    session = load_session(a.session)
    print("signal %s sha256 %s" % (os.path.basename(a.signal), sha256(a.signal)))
    print("sim %s sha256 %s" % (os.path.basename(a.sim), sha256(a.sim)))
    print("accepted runs: %s" % " ".join("%s=%s" % (k, v["name"]) for k, v in sorted(session["accepted"].items())))
    res = score(session, signal, sim, a.image)
    for eid, meas, o in res:
        print("%s | %s | %s" % (eid, meas, fmt(o)))
    if a.json:
        with open(a.json, "w") as fh:
            json.dump([{"id": eid, "measurement": meas, "outcome": o} for eid, meas, o in res], fh, indent=1)


if __name__ == "__main__":
    main()

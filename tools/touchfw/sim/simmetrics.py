#!/usr/bin/env python3
import argparse
import bisect
import gzip
import json
import math
import os
import re
import statistics
import subprocess
import sys
import tempfile

GRID_X = 60.0
GRID_Y = 480.0 / 13
X_LINES = tuple(GRID_X * k for k in range(1, 8))
Y_LINES = tuple(GRID_Y * k for k in range(1, 13))
CORNER_X, CORNER_Y = 15.0, 9.0
LEAVE_X, LEAVE_Y = 30.0, 18.0
NS = 1_000_000_000
DROPOUT_NS = 400_000_000
SILENT_GAP_NS = 1_500_000_000
PHASE_NS = 250_000_000
REST_UNITS_PER_S = 10.0
REST_MIN_NS = 500_000_000
REST_EDGE_NS = 150_000_000
JITTER_NS = 1_000_000_000
JITTER_MIN = 10
SNAP_FACTORS = (0.59, 0.39)
SNAP_TOL = 0.03
SNAP_MIN_COORD = 20
SNAP_JUMP = 150.0
BIG_STEP = 40.0
WRAP = 1 << 32
PR24_BRANCH = "origin/claude/project-thread-3bjdnn"
PR24_TOOL = "tools/perf/touchmetrics.py"
PR24_CAPTURES = "tools/perf/captures"
EXPECTED_CAPTURES = 157
PUBLISHED = {
    "F": (["016b6-65496-u16-finger-214806", "016b6-65496-u16-finger-215340", "016b6-65496-u16-finger-215920",
           "016b6-65496-u16-finger-220459"], [18, 2, 4, 0]),
    "H": (["016b6-65496-u16_01605-32-finger-215052", "016b6-65496-u16_01605-32-finger-215633",
           "016b6-65496-u16_01605-32-finger-220206", "016b6-65496-u16_01605-32-finger-221840",
           "016b6-65496-u16_01605-32-finger-222108", "016b6-65496-u16_01605-32-finger-222347"],
          [25, 16, 18, 12, 11, 15]),
}


class Read:
    __slots__ = ("t", "points", "status", "x", "y", "pressed", "raw")

    def __init__(self, t, points, status, x, y, raw=None):
        self.t, self.points, self.status, self.x, self.y = t, points, status, x, y
        self.pressed = points > 0 and status == 3
        self.raw = raw


def text_lines(path):
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt") as f:
        for line in f:
            yield line.split()


def load_capture(path):
    reads, counts = [], []
    for f in text_lines(path):
        if not f:
            continue
        if f[0] == "D" and len(f) >= 8:
            raw = bytes.fromhex(f[8]) if len(f) > 8 and len(f[8]) == 56 else None
            reads.append(Read(int(f[1]), int(f[3]), int(f[4]), int(f[5]), int(f[6]), raw))
        elif f[0] == "C" and len(f) >= 4 and f[3] == "1":
            counts.append((int(f[1]), int(f[2])))
    reads.sort(key=lambda r: r.t)
    counts.sort()
    return reads, counts


def decode_report(b):
    return (b[5] & 0x7F, (b[0] & 0x0F) >> 1, (b[1] << 4) | (b[3] >> 4), (b[2] << 4) | (b[3] & 0x0F), b[6])


def record_to_touchprobe(lines):
    out = []
    for f in lines:
        if not f:
            continue
        tag = f[0]
        if tag in ("F", "R") and len(f) >= 2:
            out.append(f"{tag} {f[1]}")
        elif tag == "D" and len(f) >= 4:
            b = bytes.fromhex(f[3])
            if len(b) < 7:
                out.append(f"E {f[1]}")
                continue
            p, s, x, y, c = decode_report(b)
            out.append(f"D {f[1]} {f[2]} {p} {s} {x} {y} {c} {b.hex()}")
        elif tag == "C" and len(f) >= 5:
            out.append(f"C {f[1]} {f[3]} {1 if f[4] == 'ok' else 0}")
        elif tag == "X" and len(f) >= 2:
            out.append(f"E {f[1]}")
    return out


def quantile(values, q):
    if not values:
        return None
    s = sorted(values)
    return s[min(len(s) - 1, int(q * (len(s) - 1) + 0.5))]


def round_or_none(v, digits=2):
    return None if v is None else round(v, digits)


def div_or_none(a, b):
    return a / b if b else None


def corner_at(x, y):
    for i, gx in enumerate(X_LINES):
        if abs(x - gx) > CORNER_X:
            continue
        for j, gy in enumerate(Y_LINES):
            if abs(y - gy) <= CORNER_Y:
                return i, j
    return None


def by_column_line(x):
    return any(abs(x - gx) <= CORNER_X for gx in X_LINES)


def split_contacts(reads):
    idx = [i for i, r in enumerate(reads) if r.pressed]
    contacts, dropouts, lift_gaps = [], [], []
    if not idx:
        return contacts, dropouts, lift_gaps
    cur = [idx[0]]
    for a, b in zip(idx, idx[1:]):
        gap = reads[b].t - reads[a].t
        inner = b - a - 1
        if gap < DROPOUT_NS or (inner == 0 and gap < SILENT_GAP_NS):
            if inner:
                dropouts.append((len(contacts), a, b))
            cur.append(b)
        else:
            contacts.append(cur)
            lift_gaps.append(gap)
            cur = [b]
    contacts.append(cur)
    return contacts, dropouts, lift_gaps


def phase_labels(reads, contact):
    n = len(contact)
    ts = [reads[i].t for i in contact]
    xs = [reads[i].x for i in contact]
    ys = [reads[i].y for i in contact]
    out = [None] * n
    lo = hi = 0
    for k in range(n):
        t = ts[k]
        while ts[lo] < t - PHASE_NS:
            lo += 1
        while hi + 1 < n and ts[hi + 1] <= t + PHASE_NS:
            hi += 1
        if k - lo + 1 < 2 or hi - k + 1 < 2:
            continue
        x0 = statistics.median(xs[lo:k + 1])
        y0 = statistics.median(ys[lo:k + 1])
        x1 = statistics.median(xs[k:hi + 1])
        y1 = statistics.median(ys[k:hi + 1])
        span = max((statistics.mean(ts[k:hi + 1]) - statistics.mean(ts[lo:k + 1])) / 1e9, 0.02)
        out[k] = "rest" if math.hypot(x1 - x0, y1 - y0) / span < REST_UNITS_PER_S else "moving"
    for k in range(1, n):
        if out[k] is None:
            out[k] = out[k - 1]
    for k in range(n - 2, -1, -1):
        if out[k] is None:
            out[k] = out[k + 1]
    out = [v or "moving" for v in out]
    for a, b in runs_of(out):
        if out[a] == "rest" and ts[b] - ts[a] < REST_MIN_NS:
            out[a:b + 1] = ["moving"] * (b - a + 1)
    return out


def runs_of(labels):
    res = []
    a = 0
    while a < len(labels):
        b = a
        while b + 1 < len(labels) and labels[b + 1] == labels[a]:
            b += 1
        res.append((a, b))
        a = b + 1
    return res


def count_crossings(points):
    count, inside = 0, None
    for (xa, ya), (xb, yb) in zip(points, points[1:]):
        n = max(1, int(math.ceil(max(abs(xb - xa), abs(yb - ya)))))
        for s in range(1, n + 1):
            x = xa + (xb - xa) * s / n
            y = ya + (yb - ya) * s / n
            if inside is not None and (abs(x - X_LINES[inside[0]]) > LEAVE_X or abs(y - Y_LINES[inside[1]]) > LEAVE_Y):
                inside = None
            c = corner_at(x, y)
            if c is not None and c != inside:
                count += 1
                inside = c
    return count


def counter_classes(counts, spans):
    acc = {}
    for (t0, c0), (t1, c1) in zip(counts, counts[1:]):
        dt = (t1 - t0) / 1e9
        if dt <= 0 or dt > 1:
            continue
        mid = (t0 + t1) // 2
        cls = "idle"
        for a, b, ts, labels in spans:
            if a <= mid <= b:
                k = bisect.bisect_right(ts, mid) - 1
                cls = labels[max(0, min(len(ts) - 1, k))]
                break
        frames, secs = acc.get(cls, (0, 0.0))
        acc[cls] = (frames + (c1 - c0) % WRAP, secs + dt)
    return {k: (f / s if s > 0 else None) for k, (f, s) in acc.items()}


def capture_names(path):
    base = re.sub(r"\.txt(\.gz)?$", "", os.path.basename(path))
    m = re.match(r"sweep-(.+?)-(finger-)?(\d{6})$", base)
    return (base, m.group(1), m.group(3)) if m else (base, None, None)


def is_snap(a, b):
    if not (a.x > SNAP_MIN_COORD and a.y > SNAP_MIN_COORD):
        return False
    return any(abs(b.x / a.x - f) <= SNAP_TOL and abs(b.y / a.y - f) <= SNAP_TOL for f in SNAP_FACTORS)


def analyse_reads(reads, counts, name="", mm_per_unit=0.16):
    base, image, clock = capture_names(name)
    contacts, drop_idx, lift_gaps = split_contacts(reads)
    first = next((r.t for r in reads if r.pressed), reads[0].t if reads else 0)
    label_of, spans = {}, []
    n_int = {"rest": 0, "moving": 0}
    t_int = {"rest": 0.0, "moving": 0.0}
    path_units = 0.0
    cross_all = cross_moving = 0
    radii = []
    rest_secs = 0.0
    big_after = big_without = 0
    n_ratio = n_jump = 0
    snaps = []
    for contact in contacts:
        labels = phase_labels(reads, contact)
        ts = [reads[i].t for i in contact]
        for i, lab in zip(contact, labels):
            label_of[i] = lab
        spans.append((ts[0], ts[-1], ts, labels))
        pts = [(reads[i].x, reads[i].y) for i in contact]
        cross_all += count_crossings(pts)
        run = []
        for k in range(len(contact) - 1):
            a, b = reads[contact[k]], reads[contact[k + 1]]
            n_int[labels[k]] += 1
            t_int[labels[k]] += (b.t - a.t) / 1e9
            step = math.hypot(b.x - a.x, b.y - a.y)
            if labels[k] == "moving":
                path_units += step
                if not run:
                    run.append(pts[k])
                run.append(pts[k + 1])
            elif run:
                cross_moving += count_crossings(run)
                run = []
            gap = contact[k + 1] - contact[k] > 1
            if step > BIG_STEP:
                if gap:
                    big_after += 1
                else:
                    big_without += 1
            if not gap:
                r_hit = is_snap(a, b)
                j_hit = step > SNAP_JUMP
                n_ratio += r_hit
                n_jump += j_hit
                if r_hit or j_hit:
                    snaps.append({"t": round_or_none((b.t - first) / 1e9, 3), "from": [a.x, a.y], "to": [b.x, b.y]})
        if run:
            cross_moving += count_crossings(run)
        for s, e in runs_of(labels):
            if labels[s] != "rest":
                continue
            lo, hi = ts[s] + REST_EDGE_NS, ts[e] - REST_EDGE_NS
            if hi - lo < JITTER_NS:
                continue
            rest_secs += (hi - lo) / 1e9
            w = lo
            while w + JITTER_NS <= hi:
                win = [pts[k] for k in range(s, e + 1) if w <= ts[k] < w + JITTER_NS]
                if len(win) >= JITTER_MIN:
                    cx = statistics.mean(p[0] for p in win)
                    cy = statistics.mean(p[1] for p in win)
                    radii.extend(math.hypot(p[0] - cx, p[1] - cy) for p in win)
                w += JITTER_NS
    drops = []
    for _, a, b in drop_idx:
        ra, rb, rg = reads[a], reads[b], reads[a + 1:b]
        mx, my = (ra.x + rb.x) / 2, (ra.y + rb.y) / 2
        drops.append({
            "t": round_or_none((reads[a + 1].t - first) / 1e9, 3),
            "reads": len(rg),
            "pattern": "status0+count0" if any(g.points == 0 for g in rg) else "status0",
            "ms": round_or_none((rb.t - reads[a + 1].t) / 1e6, 1),
            "span_ms": round_or_none((rb.t - ra.t) / 1e6, 1),
            "before": [ra.x, ra.y],
            "after": [rb.x, rb.y],
            "jump": round_or_none(math.hypot(rb.x - ra.x, rb.y - ra.y), 1),
            "corner": corner_at(mx, my) is not None,
            "near_column": by_column_line(mx),
            "phase": label_of.get(a),
        })
    ms = [d["ms"] for d in drops]
    pressed = [r for r in reads if r.pressed]
    n_all = n_int["rest"] + n_int["moving"]
    t_all = t_int["rest"] + t_int["moving"]
    rates = counter_classes(counts, spans)
    mm = path_units * mm_per_unit
    nd = len(drops)
    nc = sum(1 for d in drops if d["corner"])
    return {
        "name": base,
        "image": image,
        "clock": clock,
        "pressed_reads": len(pressed),
        "contact_s": round_or_none(t_all, 2),
        "rest_s": round_or_none(t_int["rest"], 2),
        "moving_s": round_or_none(t_int["moving"], 2),
        "rate": round_or_none(div_or_none(n_all, t_all)),
        "rate_rest": round_or_none(div_or_none(n_int["rest"], t_int["rest"])),
        "rate_moving": round_or_none(div_or_none(n_int["moving"], t_int["moving"])),
        "counter_rest": round_or_none(rates.get("rest")),
        "counter_moving": round_or_none(rates.get("moving")),
        "counter_idle": round_or_none(rates.get("idle")),
        "jitter_rest_s": round_or_none(rest_secs, 1),
        "jitter_rms": round_or_none(math.sqrt(sum(v * v for v in radii) / len(radii)) if radii else None),
        "jitter_p95": round_or_none(quantile(radii, 0.95)),
        "dropouts": nd,
        "dropouts_corner": nc,
        "dropouts_near_column": sum(1 for d in drops if d["near_column"]),
        "dropouts_rest": sum(1 for d in drops if d["phase"] == "rest"),
        "dropouts_one_read": sum(1 for d in drops if d["pattern"] == "status0"),
        "dropout_ms_p50": round_or_none(quantile(ms, 0.5), 1),
        "dropout_ms_p90": round_or_none(quantile(ms, 0.9), 1),
        "dropout_ms_max": round_or_none(max(ms), 1) if ms else None,
        "dropouts_over_110ms": sum(1 for v in ms if v > 110),
        "dropouts_over_150ms": sum(1 for v in ms if v > 150),
        "dropouts_over_200ms": sum(1 for v in ms if v > 200),
        "dropout_reads_max": max((d["reads"] for d in drops), default=0),
        "relanding_jump_p50": round_or_none(quantile([d["jump"] for d in drops], 0.5), 1),
        "path_moving_mm": round_or_none(mm, 1),
        "corner_crossings": cross_all,
        "corner_crossings_moving": cross_moving,
        "dropouts_per_crossing": round_or_none(div_or_none(nd, cross_all), 3),
        "corner_dropouts_per_crossing": round_or_none(div_or_none(nc, cross_all), 3),
        "dropouts_per_100mm": round_or_none(div_or_none(nd * 100.0, mm), 3),
        "snaps": len(snaps),
        "snaps_ratio": n_ratio,
        "snaps_jump": n_jump,
        "steps_over_40_after_unpressed": big_after,
        "steps_over_40_without_unpressed": big_without,
        "lifts": len(lift_gaps),
        "ambiguous_lifts": [round_or_none(g / 1e6, 0) for g in lift_gaps if g < SILENT_GAP_NS],
        "x_min": min((r.x for r in pressed), default=None),
        "x_max": max((r.x for r in pressed), default=None),
        "y_min": min((r.y for r in pressed), default=None),
        "y_max": max((r.y for r in pressed), default=None),
        "dropout_list": drops,
        "snap_list": snaps,
    }


def analyse_file(path, mm_per_unit=0.16):
    reads, counts = load_capture(path)
    return analyse_reads(reads, counts, path, mm_per_unit)


QUIET_FRAME_NS = 9_080_000
STEP_LO_NS, STEP_HI_NS = -8_000_000, 30_000_000
TOUCHED_FRAME_MAX_NS = 50_000_000
NEAR_UNITS = 80.0
SPEED_BINS = (0.0, 50.0, 150.0, 300.0)
FLING_NS = 80_000_000


def step_rule(dc, dt_ns, tq_ns=QUIET_FRAME_NS):
    def inside(s):
        return s >= 1 and (s - 1) * tq_ns + STEP_LO_NS <= dt_ns <= (s - 1) * tq_ns + STEP_HI_NS
    if inside(dc):
        return dc
    hits = [s for s in (dc - 1, dc + 1) if inside(s)]
    return hits[0] if len(hits) == 1 else None


def step_rule_v7(dc, dt_ns, tq_ns=QUIET_FRAME_NS, frame_max_ns=TOUCHED_FRAME_MAX_NS):
    if dc < 1:
        return None
    return dc if (dc - 1) * tq_ns + STEP_LO_NS <= dt_ns <= dc * frame_max_ns else None


def counter_after_reads(reads, counts, window_ns=10_000_000):
    times = [c[0] for c in counts]
    out = []
    for r in reads:
        k = bisect.bisect_left(times, r.t)
        hit = None
        if k < len(counts) and counts[k][0] - r.t <= window_ns and counts[k][2]:
            hit = counts[k][1]
        out.append(hit)
    return out


def frame_steps(reads, counts, falls, rule=step_rule):
    ctr = counter_after_reads(reads, counts)
    pub = []
    for r in reads:
        k = bisect.bisect_right(falls, r.t) - 1
        pub.append(falls[k] if k >= 0 else None)
    steps = [None]
    for i in range(1, len(reads)):
        a, b = ctr[i - 1], ctr[i]
        if a is None or b is None or pub[i - 1] is None or pub[i] is None:
            steps.append(None)
            continue
        steps.append(rule((b - a) % WRAP, pub[i] - pub[i - 1]))
    return steps, sum(1 for c in ctr if c is not None) / len(reads) if reads else 0.0


def is_event0(r):
    return r.points > 0 and r.status == 0


def hold_events(reads, steps, dropout_ns=DROPOUT_NS):
    hidden, visible, long_steps, patterns = [], [], [], []
    for i in range(1, len(reads)):
        a, b = reads[i - 1], reads[i]
        s = steps[i]
        if a.pressed and b.pressed and s is not None:
            if s > 3:
                long_steps.append((i, s))
            nxt = reads[i + 1] if i + 1 < len(reads) else None
            if s == 5 and nxt is not None and nxt.pressed:
                hidden.append(i)
        if is_event0(b) and a.pressed:
            back = next((j for j in range(i + 1, len(reads)) if reads[j].pressed), None)
            if back is not None and reads[back].t - b.t < dropout_ns:
                visible.append(i)
            prev = steps[i - 1] if i >= 2 and reads[i - 2].pressed else None
            patterns.append((steps[i], prev))
    return {"hidden_type": hidden, "visible_dropouts": visible, "steps_above_3": long_steps,
            "event0_patterns": patterns}


def report_points(raw):
    if raw is None or len(raw) < 7:
        return []
    n = raw[5] & 0x7F
    out = []
    for i in range(min(n, 4)):
        o = 0 if i == 0 else 7 + 5 * (i - 1)
        b = raw[o:o + 5]
        if len(b) < 5:
            break
        out.append({"id": b[0] >> 4, "event": (b[0] & 0x0F) >> 1, "x": (b[1] << 4) | (b[3] >> 4),
                    "y": (b[2] << 4) | (b[3] & 0x0F), "amp": b[4]})
    return out


def unwrap_amplitudes(values, stale=None):
    out = []
    prev = None
    for k, v in enumerate(values):
        if stale and stale[k]:
            out.append(None)
            continue
        if prev is None:
            u = v
        else:
            d = (v - prev) % 256
            if d > 127:
                d -= 256
            u = prev + d
        out.append(u)
        prev = u
    return out


def load_host(path):
    reads, falls, counts = [], [], []
    for f in text_lines(path):
        if not f:
            continue
        if f[0] == "D" and len(f) >= 8:
            raw = bytes.fromhex(f[8]) if len(f) > 8 and len(f[8]) >= 14 else None
            reads.append(Read(int(f[1]), int(f[3]), int(f[4]), int(f[5]), int(f[6]), raw))
        elif f[0] == "F" and len(f) >= 2:
            falls.append(int(f[1]))
        elif f[0] == "C" and len(f) >= 4:
            counts.append((int(f[1]), int(f[2]), f[3] == "1"))
    reads.sort(key=lambda r: r.t)
    falls.sort()
    return reads, falls, counts


class TrueContact:
    def __init__(self, track):
        self.track = track
        self.fid = track.fid
        self.t_on = track.start + track.on // 2
        self.t_off = track.end - track.off // 2
        self.static = all(seg[0] == "hold" for seg in track.path.segs)

    def pos(self, t):
        t = min(max(t, self.track.start), self.track.end)
        return self.track.path.at(t - self.track.start)

    def vel(self, t, h=1_000_000):
        (x0, y0), (x1, y1) = self.pos(t - h), self.pos(t + h)
        return (x1 - x0) / (2 * h / 1e9), (y1 - y0) / (2 * h / 1e9)

    def active(self, t, before=0, after=0):
        return self.t_on - before <= t <= self.t_off + after


def summary_stats(values):
    v = [x for x in values if x is not None]
    if not v:
        return {"n": 0}
    rms = math.sqrt(sum(x * x for x in v) / len(v))
    return {"n": len(v), "p50": round_or_none(quantile(v, 0.5), 2), "p95": round_or_none(quantile(v, 0.95), 2),
            "max": round_or_none(max(v), 2), "rms": round(rms, 2)}


def speed_bin(v):
    k = 0
    for i, lo in enumerate(SPEED_BINS):
        if v >= lo:
            k = i
    return k


def interior(x, y):
    return GRID_X <= x <= 480 - GRID_X and GRID_Y <= y <= 480 - GRID_Y


TRUTH_AT = "INT fall (publish) minus truth_offset_ns; the scan mid time is earlier by about half a scan plus detection, so a moving finger shows a speed-proportional lag in the position error unless an offset from the frame trace is given"


def host_metrics(path, scenario, truth_offset_ns=0):
    reads, falls, counts = load_host(path)
    contacts = [TrueContact(tr) for tr in scenario.tracks]
    by_fid = {c.fid: c for c in contacts}
    steps, counter_share = frame_steps(reads, counts, falls)
    counter_mode = counter_share >= 0.9

    def t_pub(r):
        k = bisect.bisect_right(falls, r.t) - 1
        return (falls[k] if k >= 0 else r.t) - truth_offset_ns

    def pressed_points(r):
        return [p for p in report_points(r.raw) if p["event"] == 3] if r.raw else (
            [{"id": 0, "event": 3, "x": r.x, "y": r.y, "amp": None}] if r.pressed else [])

    def nearest(t, x, y, after=50_000_000):
        best = None
        for c in contacts:
            if not c.active(t, 20_000_000, after):
                continue
            cx, cy = c.pos(t)
            d = math.hypot(x - cx, y - cy)
            if best is None or d < best[0]:
                best = (d, c)
        return best

    down, lift_ev, lift_c0, last_move, vel50, vel100, missing_down = [], [], [], [], [], [], 0
    lift_events = []
    for i, c in enumerate(contacts):
        nxt = min((d.t_on for d in contacts if d.t_on > c.t_on), default=None)
        first = None
        for r in reads:
            if r.t < c.t_on or r.t > c.t_off + 300_000_000:
                continue
            tp = t_pub(r)
            if any(math.hypot(p["x"] - c.pos(tp)[0], p["y"] - c.pos(tp)[1]) <= NEAR_UNITS for p in pressed_points(r)):
                first = r
                break
        if first is None:
            missing_down += 1
            continue
        down.append((first.t - c.t_on) / 1e6)
        others = [d for d in contacts if d is not c and d.active(c.t_off, 0, 300_000_000)]
        if others:
            continue
        limit = nxt if nxt is not None else c.t_off + 3 * NS
        rel = next((r for r in reads if c.t_off <= r.t < limit and not pressed_points(r)), None)
        c0 = next((r for r in reads if c.t_off <= r.t < limit and r.points == 0), None)
        if rel is None:
            continue
        lift_ev.append((rel.t - c.t_off) / 1e6)
        if c0 is not None:
            lift_c0.append((c0.t - c.t_off) / 1e6)
        before = [r for r in reads if c.t_on <= r.t < rel.t and pressed_points(r)]
        moved = None
        for a, b in zip(before, before[1:]):
            if (a.x, a.y) != (b.x, b.y):
                moved = b
        if moved is not None:
            last_move.append((rel.t - moved.t) / 1e6)
        lift_events.append((c, rel))
        vx, vy = c.vel(c.t_off - 2_000_000)
        vt = math.hypot(vx, vy)
        if vt > 50:
            for w, acc in ((50_000_000, vel50), (100_000_000, vel100)):
                win = [r for r in before if r.t >= rel.t - w]
                if len(win) >= 2 and win[-1].t > win[0].t:
                    vh = math.hypot(win[-1].x - win[0].x, win[-1].y - win[0].y) / ((win[-1].t - win[0].t) / 1e9)
                    acc.append(vh / vt)

    errors, err_read, err_int, err_edge, jitter, snaps_truth = [], [], [], [], [], 0
    ghosts = stale = 0
    ordinary = {k: [] for k in range(len(SPEED_BINS))}
    gap_steps = []
    intervals = [b.t - a.t for a, b in zip(reads, reads[1:]) if a.pressed and b.pressed]
    typical = quantile(intervals, 0.5) or 15_000_000
    prev = None
    for idx, r in enumerate(reads):
        pts = pressed_points(r)
        tp = t_pub(r)
        for p in pts:
            hit = nearest(tp, p["x"], p["y"])
            if hit is None or hit[0] > NEAR_UNITS:
                ended = any(c.t_off < tp <= c.t_off + 2 * NS for c in contacts)
                if ended and not any(c.active(tp) for c in contacts):
                    stale += 1
                else:
                    ghosts += 1
                continue
            d, c = hit
            errors.append(d)
            cx, cy = c.pos(r.t)
            err_read.append(math.hypot(p["x"] - cx, p["y"] - cy))
            tx, ty = c.pos(tp)
            (err_int if interior(tx, ty) else err_edge).append(d)
            if c.static and c.t_on + 200_000_000 <= tp <= c.t_off - 100_000_000:
                jitter.append(d)
            if prev is not None and prev.pressed and d > BIG_STEP:
                snaps_truth += 1
            vx, vy = c.vel(tp)
            b = speed_bin(math.hypot(vx, vy))
            if counter_mode:
                gap = prev is not None and prev.pressed and steps[idx] is not None and steps[idx] >= 3
            else:
                gap = prev is not None and prev.pressed and r.t - prev.t > max(2.5 * typical, 25_000_000)
            if gap:
                gap_steps.append((d, b))
            else:
                ordinary[b].append(d)
        prev = r
    ref95 = {k: quantile(v, 0.95) for k, v in ordinary.items()}
    norm = [d / max(ref95[b] or 1.0, 1.0) for d, b in gap_steps]
    extrap = []
    for c, rel in lift_events:
        before = [r for r in reads if r.t < rel.t and pressed_points(r)]
        if len(before) >= 2 and before[-1].t - before[-2].t > max(2.5 * typical, 25_000_000):
            r = before[-1]
            tx, ty = c.pos(t_pub(r))
            vx, vy = c.vel(c.t_off - 2_000_000)
            b = speed_bin(math.hypot(vx, vy))
            extrap.append(math.hypot(r.x - tx, r.y - ty) / max(ref95[b] or 1.0, 1.0))

    switches = 0
    for c in contacts:
        ids = []
        for r in reads:
            if not c.active(r.t):
                continue
            tp = t_pub(r)
            cx, cy = c.pos(tp)
            near = [p for p in pressed_points(r) if math.hypot(p["x"] - cx, p["y"] - cy) <= NEAR_UNITS]
            if near:
                ids.append(min(near, key=lambda p: math.hypot(p["x"] - cx, p["y"] - cy))["id"])
        switches += sum(1 for a, b in zip(ids, ids[1:]) if a != b)
    min_two = None
    for r in reads:
        if len(pressed_points(r)) < 2:
            continue
        act = [c for c in contacts if c.active(t_pub(r))]
        for i in range(len(act)):
            for j in range(i + 1, len(act)):
                (ax, ay), (bx, by) = act[i].pos(t_pub(r)), act[j].pos(t_pub(r))
                d = math.hypot(ax - bx, ay - by)
                min_two = d if min_two is None else min(min_two, d)

    pairs = []
    for a, b, off in getattr(scenario, "pairs", []):
        ca, cb = by_fid[a.fid], by_fid[b.fid]
        lifted = next((r for r in reads if ca.t_off <= r.t <= cb.t_on + 200_000_000 and not pressed_points(r)), None)
        again = lifted is not None and any(lifted.t < r.t <= cb.t_off + 200_000_000 and pressed_points(r) for r in reads)
        pairs.append((off, bool(again)))
    share = {}
    for off, ok in pairs:
        n, k = share.get(off, (0, 0))
        share[off] = (n + 1, k + ok)
    separation = None
    for off in sorted(share, reverse=True):
        n, k = share[off]
        if k / n >= 0.95:
            separation = off
        else:
            break

    amps = {}
    stale_amp = wraps = 0
    for r in reads:
        for p in report_points(r.raw) if r.raw else []:
            if p["event"] == 3:
                amps.setdefault(p["id"], []).append((r.t, p["amp"]))
    for seq in amps.values():
        flags = [k > 0 and seq[k][0] - seq[k - 1][0] > max(2.5 * typical, 25_000_000) and seq[k][1] == seq[k - 1][1]
                 for k in range(len(seq))]
        stale_amp += sum(flags)
        u = unwrap_amplitudes([v for _, v in seq], flags)
        raw = [v for _, v in seq]
        wraps += sum(1 for a, b in zip(u, raw) if a is not None and a != b)

    path_units, crossings = 0.0, 0
    for c in contacts:
        pts = [c.pos(t) for t in range(c.t_on, c.t_off, 2_000_000)]
        path_units += sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(pts, pts[1:]))
        crossings += count_crossings(pts) if len(pts) > 1 else 0

    return {
        "scenario": getattr(scenario, "sid", None),
        "truth_time": TRUTH_AT,
        "truth_offset_ns": truth_offset_ns,
        "silent_gap_rule": "step_rule >= 3 frames (counter after every report)" if counter_mode else
                           "time rule: interval > 2.5 x median and >= 25 ms (no counter after every report)",
        "true_contacts": len(contacts),
        "touch_down_ms": summary_stats(down),
        "touch_down_missing": missing_down,
        "lift_event0_ms": summary_stats(lift_ev),
        "lift_count0_ms": summary_stats(lift_c0),
        "last_move_to_release_ms": summary_stats(last_move),
        "last_move_under_80ms_share": round_or_none(div_or_none(sum(1 for v in last_move if v < FLING_NS / 1e6), len(last_move)), 3),
        "release_velocity_ratio_50ms": summary_stats(vel50),
        "release_velocity_ratio_100ms": summary_stats(vel100),
        "position_error": summary_stats(errors),
        "position_error_read_time": summary_stats(err_read),
        "position_error_interior": summary_stats(err_int),
        "position_error_edge": summary_stats(err_edge),
        "truth_jitter": summary_stats(jitter),
        "truth_snaps": snaps_truth,
        "step_error_after_gap_normalised": summary_stats(norm),
        "extrapolated_error_normalised": summary_stats(extrap),
        "double_tap_share": {str(k): round(v[1] / v[0], 3) for k, v in sorted(share.items())},
        "double_tap_separation_ms": separation,
        "ghost_points": ghosts,
        "stale_points": stale,
        "id_switches": switches,
        "min_separation_reported_as_two": round_or_none(min_two, 1),
        "amplitude_stale_reports": stale_amp,
        "amplitude_wraps": wraps,
        "true_path_units": round(path_units, 1),
        "true_corner_crossings": crossings,
    }


def repo_root():
    return os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))


def git(args, root, binary=False):
    r = subprocess.run(["git", "-C", root] + args, capture_output=True, check=True)
    return r.stdout if binary else r.stdout.decode()


def is_touchprobe(data, name):
    if name.endswith(".gz"):
        data = gzip.decompress(data)
    seen = False
    for line in data.decode(errors="replace").splitlines()[:400]:
        f = line.split()
        if not f:
            continue
        if f[0] not in ("D", "F", "R", "C", "CE", "E", "M"):
            return False
        seen = True
    return seen


def extract_pr24(root, branch, dest, skipped=None):
    os.makedirs(os.path.join(dest, "captures"), exist_ok=True)
    tool = os.path.join(dest, "touchmetrics.py")
    with open(tool, "wb") as f:
        f.write(git(["show", f"{branch}:{PR24_TOOL}"], root, binary=True))
    files = []
    for p in git(["ls-tree", "-r", "--name-only", branch, PR24_CAPTURES], root).split():
        if not (p.endswith(".txt") or p.endswith(".txt.gz")):
            continue
        data = git(["show", f"{branch}:{p}"], root, binary=True)
        if not is_touchprobe(data, p):
            if skipped is not None:
                skipped.append(p)
            continue
        out = os.path.join(dest, "captures", p[len(PR24_CAPTURES) + 1:])
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with open(out, "wb") as f:
            f.write(data)
        files.append(out)
    return tool, sorted(files)


def normalise(v):
    return json.loads(json.dumps(v))


def compare_rows(theirs, ours):
    diffs = []
    keys = set(theirs) | set(ours)
    for k in sorted(keys):
        if normalise(theirs.get(k)) != normalise(ours.get(k)):
            diffs.append(k)
    return diffs


def equivalence(root, branch, dest, quiet=False, fault=False):
    global DROPOUT_NS
    if fault:
        DROPOUT_NS = 300_000_000
    skipped = []
    tool, files = extract_pr24(root, branch, dest, skipped)
    commit = git(["rev-parse", branch], root).strip()
    jl = os.path.join(dest, "touchmetrics.jsonl")
    subprocess.run([sys.executable, "-B", "-I", tool, "--no-table", "--jsonl", jl] + files, check=True,
                   cwd=dest, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
    with open(jl) as f:
        theirs = [json.loads(line) for line in f]
    failures = []
    if len(files) != EXPECTED_CAPTURES:
        failures.append(f"{len(files)} touchprobe captures on {branch} ({commit[:12]}), expected {EXPECTED_CAPTURES}")
    if len(theirs) != len(files):
        failures.append(f"row count {len(theirs)} against {len(files)} files")
    statuses = set()
    for path in files:
        statuses |= {r.status for r in load_capture(path)[0]}
    by_name = {}
    for path, row in zip(files, theirs):
        ours = analyse_file(path)
        d = compare_rows(row, ours)
        if d:
            failures.append(f"{os.path.basename(path)}: {', '.join(d)}")
        by_name[ours["name"]] = ours
    for label, (names, counts) in PUBLISHED.items():
        got = []
        for n in names:
            key = next((k for k in by_name if k == "sweep-" + n), None)
            got.append(by_name[key]["dropouts"] if key else None)
        if got != counts:
            failures.append(f"published {label} dropouts {counts}, simmetrics {got}")
        elif not quiet:
            print(f"published {label}: {got}")
    if not quiet:
        fields = len(theirs[0]) if theirs else 0
        print(f"branch {branch} at {commit[:12]}; captures {len(files)} (expected {EXPECTED_CAPTURES}), skipped "
              f"{len(skipped)} non-capture text files; fields per capture {fields}; mismatches {len(failures)}")
        print(f"statuses present in the captures: {sorted(statuses)}; never present: every other status, the "
              f"recording format (D lines with hex only), counter reads after every report, more than one point "
              f"(touchprobe logs point 0 only); those paths are covered by the unit tests, not by this check")
        for line in failures:
            print("MISMATCH " + line)
    return failures


def main(argv=None):
    ap = argparse.ArgumentParser(prog="simmetrics.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("analyse")
    a.add_argument("files", nargs="+")
    a.add_argument("--record", action="store_true")
    a.add_argument("--mm-per-unit", type=float, default=0.16)
    c = sub.add_parser("convert")
    c.add_argument("file")
    h = sub.add_parser("host")
    h.add_argument("file")
    h.add_argument("--scenario", required=True)
    h.add_argument("--truth-offset-ms", type=float, default=0.0)
    e = sub.add_parser("equivalence")
    e.add_argument("--branch", default=PR24_BRANCH)
    e.add_argument("--out", default=None)
    e.add_argument("--fault", action="store_true")
    t = sub.add_parser("selftest")
    t.add_argument("--fault", action="store_true")
    args = ap.parse_args(argv)
    if args.cmd == "analyse":
        for p in args.files:
            if args.record:
                out_dir = os.path.join(repo_root(), "out", "touchfw-sim")
                os.makedirs(out_dir, exist_ok=True)
                with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False, dir=out_dir) as tmp:
                    tmp.write("\n".join(record_to_touchprobe(text_lines(p))) + "\n")
                try:
                    row = analyse_file(tmp.name, args.mm_per_unit)
                finally:
                    os.unlink(tmp.name)
                row["name"] = capture_names(p)[0]
            else:
                row = analyse_file(p, args.mm_per_unit)
            print(json.dumps(row))
        return 0
    if args.cmd == "host":
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import scenarios
        row = analyse_file(args.file)
        row["host"] = host_metrics(args.file, scenarios.build(args.scenario), int(args.truth_offset_ms * 1e6))
        print(json.dumps(row))
        return 0
    if args.cmd == "convert":
        for line in record_to_touchprobe(text_lines(args.file)):
            print(line)
        return 0
    if args.cmd == "equivalence":
        root = repo_root()
        dest = args.out or os.path.join(root, "out", "touchfw-sim", "pr24")
        return 1 if equivalence(root, args.branch, dest, fault=args.fault) else 0
    if args.cmd == "selftest":
        import unittest
        here = os.path.dirname(os.path.abspath(__file__))
        if args.fault:
            sys.path.insert(0, here)
            import simmetrics as target
            target.DROPOUT_NS = 10_000_000
        suite = unittest.defaultTestLoader.discover(os.path.join(here, "tests"), pattern="test_simmetrics.py",
                                                    top_level_dir=os.path.join(here, "tests"))
        return 0 if unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful() else 1
    return 2


if __name__ == "__main__":
    sys.exit(main())

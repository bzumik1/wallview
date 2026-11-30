#!/usr/bin/env python3
import argparse
import gzip
import json
import math
import os
import random
import re
import statistics
import sys

COLUMN_PITCH = 60.0
ROW_PITCH = 480.0 / 13
COLUMN_BOUNDARIES = [COLUMN_PITCH * i for i in range(1, 8)]
ROW_BOUNDARIES = [ROW_PITCH * j for j in range(1, 13)]
CORNER_DX = 15.0
CORNER_DY = 9.0
CORNER_EXIT_DX = 30.0
CORNER_EXIT_DY = 18.0
DROPOUT_LIMIT_NS = 400_000_000
AMBIGUOUS_LIFT_NS = 1_500_000_000
PHASE_WINDOW_NS = 250_000_000
REST_SPEED = 10.0
MIN_REST_NS = 500_000_000
REST_TRIM_NS = 150_000_000
JITTER_WINDOW_NS = 1_000_000_000
JITTER_MIN_READS = 10
SNAP_RATIOS = (0.59, 0.39)
SNAP_RATIO_TOLERANCE = 0.03
SNAP_RATIO_MIN = 20
SNAP_JUMP = 150.0
BIG_STEP = 40.0
COUNTER_WRAP = 2 ** 32


def open_capture(path):
    if path.endswith(".gz"):
        return gzip.open(path, "rt")
    return open(path)


def parse(path):
    reads, counter = [], []
    with open_capture(path) as f:
        for line in f:
            p = line.split()
            if not p:
                continue
            if p[0] == "D" and len(p) >= 8:
                points, status = int(p[3]), int(p[4])
                reads.append((int(p[1]), points, status, int(p[5]), int(p[6]), points > 0 and status == 3))
            elif p[0] == "C" and len(p) >= 4 and p[3] == "1":
                counter.append((int(p[1]), int(p[2])))
    reads.sort(key=lambda r: r[0])
    counter.sort()
    return reads, counter


def pct(values, p):
    if not values:
        return None
    values = sorted(values)
    return values[min(len(values) - 1, int(p * (len(values) - 1) + 0.5))]


def corner_of(x, y):
    for i, cx in enumerate(COLUMN_BOUNDARIES):
        if abs(x - cx) <= CORNER_DX:
            for j, cy in enumerate(ROW_BOUNDARIES):
                if abs(y - cy) <= CORNER_DY:
                    return (i, j)
    return None


def near_column(x):
    return any(abs(x - cx) <= CORNER_DX for cx in COLUMN_BOUNDARIES)


def segment(reads):
    pressed = [i for i, r in enumerate(reads) if r[5]]
    contacts, dropouts, lifts = [], [], []
    if not pressed:
        return contacts, dropouts, lifts
    current = [pressed[0]]
    for a, b in zip(pressed, pressed[1:]):
        gap = reads[b][0] - reads[a][0]
        between = b - a - 1
        if gap < DROPOUT_LIMIT_NS or (between == 0 and gap < AMBIGUOUS_LIFT_NS):
            if between > 0:
                dropouts.append((len(contacts), a, b))
            current.append(b)
        else:
            contacts.append(current)
            lifts.append(gap)
            current = [b]
    contacts.append(current)
    return contacts, dropouts, lifts


def classify(reads, contact):
    n = len(contact)
    times = [reads[i][0] for i in contact]
    xs = [reads[i][3] for i in contact]
    ys = [reads[i][4] for i in contact]
    labels = []
    lo = hi = 0
    for k in range(n):
        t = times[k]
        while times[lo] < t - PHASE_WINDOW_NS:
            lo += 1
        while hi + 1 < n and times[hi + 1] <= t + PHASE_WINDOW_NS:
            hi += 1
        before = range(lo, k + 1)
        after = range(k, hi + 1)
        if len(before) < 2 or len(after) < 2:
            labels.append(None)
            continue
        bx, by = statistics.median(xs[j] for j in before), statistics.median(ys[j] for j in before)
        ax, ay = statistics.median(xs[j] for j in after), statistics.median(ys[j] for j in after)
        tb = statistics.mean(times[j] for j in before)
        ta = statistics.mean(times[j] for j in after)
        dt = max((ta - tb) / 1e9, 0.02)
        labels.append("rest" if math.hypot(ax - bx, ay - by) / dt < REST_SPEED else "moving")
    for k in range(1, n):
        if labels[k] is None:
            labels[k] = labels[k - 1]
    for k in range(n - 2, -1, -1):
        if labels[k] is None:
            labels[k] = labels[k + 1]
    labels = [lab or "moving" for lab in labels]
    k = 0
    while k < n:
        j = k
        while j + 1 < n and labels[j + 1] == labels[k]:
            j += 1
        if labels[k] == "rest" and times[j] - times[k] < MIN_REST_NS:
            for m in range(k, j + 1):
                labels[m] = "moving"
        k = j + 1
    return labels


def rest_runs(labels):
    runs = []
    k = 0
    n = len(labels)
    while k < n:
        j = k
        while j + 1 < n and labels[j + 1] == labels[k]:
            j += 1
        if labels[k] == "rest":
            runs.append((k, j))
        k = j + 1
    return runs


def corner_crossings(points):
    crossings = 0
    current = None
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        steps = max(1, int(math.ceil(max(abs(x1 - x0), abs(y1 - y0)))))
        for s in range(1, steps + 1):
            x = x0 + (x1 - x0) * s / steps
            y = y0 + (y1 - y0) * s / steps
            if current is not None:
                cx, cy = COLUMN_BOUNDARIES[current[0]], ROW_BOUNDARIES[current[1]]
                if abs(x - cx) > CORNER_EXIT_DX or abs(y - cy) > CORNER_EXIT_DY:
                    current = None
            c = corner_of(x, y)
            if c is not None and c != current:
                crossings += 1
                current = c
    return crossings


def counter_rates(counter, spans):
    sums = {}
    for (t0, c0), (t1, c1) in zip(counter, counter[1:]):
        dt = (t1 - t0) / 1e9
        if dt <= 0 or dt > 1:
            continue
        mid = (t0 + t1) // 2
        cls = "idle"
        for a, b, times, labels in spans:
            if a <= mid <= b:
                k = max(0, min(len(times) - 1, bisect_right(times, mid) - 1))
                cls = labels[k]
                break
        d = sums.setdefault(cls, [0, 0.0])
        d[0] += (c1 - c0) % COUNTER_WRAP
        d[1] += dt
    return {k: (v[0] / v[1] if v[1] > 0 else None, v[1]) for k, v in sums.items()}


def bisect_right(a, x):
    lo, hi = 0, len(a)
    while lo < hi:
        mid = (lo + hi) // 2
        if x < a[mid]:
            hi = mid
        else:
            lo = mid + 1
    return lo


def rnd(v, digits=2):
    return None if v is None else round(v, digits)


def ratio(a, b):
    return a / b if b else None


def name_fields(path):
    base = os.path.basename(path)
    base = re.sub(r"\.txt(\.gz)?$", "", base)
    m = re.match(r"sweep-(.+?)-(finger-)?(\d{6})$", base)
    if m:
        return base, m.group(1), m.group(3)
    return base, None, None


def analyse(path, mm_per_unit):
    reads, counter = parse(path)
    name, image, clock = name_fields(path)
    contacts, dropout_idx, lifts = segment(reads)
    t0 = next((r[0] for r in reads if r[5]), reads[0][0] if reads else 0)
    phase_of = {}
    spans = []
    intervals = {"rest": [0, 0.0], "moving": [0, 0.0]}
    path_moving = 0.0
    crossings = 0
    crossings_moving = 0
    jitter_radii = []
    rest_time = 0.0
    steps_big_lift = steps_big_nolift = 0
    snaps_ratio = snaps_jump = 0
    snap_list = []
    unpressed_after = {}
    for _, a, b in dropout_idx:
        unpressed_after[a] = b
    for contact in contacts:
        labels = classify(reads, contact)
        times = [reads[i][0] for i in contact]
        for i, lab in zip(contact, labels):
            phase_of[i] = lab
        spans.append((times[0], times[-1], times, labels))
        pts = [(reads[i][3], reads[i][4]) for i in contact]
        crossings += corner_crossings(pts)
        moving_pts = []
        for k in range(len(contact) - 1):
            i, j = contact[k], contact[k + 1]
            dt = (reads[j][0] - reads[i][0]) / 1e9
            intervals[labels[k]][0] += 1
            intervals[labels[k]][1] += dt
            d = math.hypot(reads[j][3] - reads[i][3], reads[j][4] - reads[i][4])
            if labels[k] == "moving":
                path_moving += d
                if not moving_pts:
                    moving_pts.append(pts[k])
                moving_pts.append(pts[k + 1])
            elif moving_pts:
                crossings_moving += corner_crossings(moving_pts)
                moving_pts = []
            lifted = j - i > 1
            if d > BIG_STEP:
                if lifted:
                    steps_big_lift += 1
                else:
                    steps_big_nolift += 1
            if not lifted:
                px, py = reads[i][3], reads[i][4]
                qx, qy = reads[j][3], reads[j][4]
                is_ratio = px > SNAP_RATIO_MIN and py > SNAP_RATIO_MIN and any(
                    abs(qx / px - r) <= SNAP_RATIO_TOLERANCE and abs(qy / py - r) <= SNAP_RATIO_TOLERANCE for r in SNAP_RATIOS)
                is_jump = d > SNAP_JUMP
                if is_ratio:
                    snaps_ratio += 1
                if is_jump:
                    snaps_jump += 1
                if is_ratio or is_jump:
                    snap_list.append({"t": rnd((reads[j][0] - t0) / 1e9, 3), "from": [px, py], "to": [qx, qy]})
        if moving_pts:
            crossings_moving += corner_crossings(moving_pts)
        for s, e in rest_runs(labels):
            a, b = times[s] + REST_TRIM_NS, times[e] - REST_TRIM_NS
            if b - a < JITTER_WINDOW_NS:
                continue
            rest_time += (b - a) / 1e9
            w = a
            while w + JITTER_WINDOW_NS <= b:
                win = [pts[k] for k in range(s, e + 1) if w <= times[k] < w + JITTER_WINDOW_NS]
                if len(win) >= JITTER_MIN_READS:
                    mx = statistics.mean(p[0] for p in win)
                    my = statistics.mean(p[1] for p in win)
                    jitter_radii.extend(math.hypot(p[0] - mx, p[1] - my) for p in win)
                w += JITTER_WINDOW_NS
    dropouts = []
    for c, a, b in dropout_idx:
        ra, rb = reads[a], reads[b]
        gap_reads = reads[a + 1:b]
        mx, my = (ra[3] + rb[3]) / 2, (ra[4] + rb[4]) / 2
        dropouts.append({
            "t": rnd((reads[a + 1][0] - t0) / 1e9, 3),
            "reads": len(gap_reads),
            "pattern": "status0+count0" if any(g[1] == 0 for g in gap_reads) else "status0",
            "ms": rnd((rb[0] - reads[a + 1][0]) / 1e6, 1),
            "span_ms": rnd((rb[0] - ra[0]) / 1e6, 1),
            "before": [ra[3], ra[4]],
            "after": [rb[3], rb[4]],
            "jump": rnd(math.hypot(rb[3] - ra[3], rb[4] - ra[4]), 1),
            "corner": corner_of(mx, my) is not None,
            "near_column": near_column(mx),
            "phase": phase_of.get(a),
        })
    ms = [d["ms"] for d in dropouts]
    pressed = [r for r in reads if r[5]]
    total_n = intervals["rest"][0] + intervals["moving"][0]
    total_t = intervals["rest"][1] + intervals["moving"][1]
    counter_rate = counter_rates(counter, spans)
    path_mm = path_moving * mm_per_unit
    n_drop = len(dropouts)
    n_corner = sum(1 for d in dropouts if d["corner"])
    return {
        "name": name,
        "image": image,
        "clock": clock,
        "pressed_reads": len(pressed),
        "contact_s": rnd(total_t, 2),
        "rest_s": rnd(intervals["rest"][1], 2),
        "moving_s": rnd(intervals["moving"][1], 2),
        "rate": rnd(ratio(total_n, total_t)),
        "rate_rest": rnd(ratio(*intervals["rest"])),
        "rate_moving": rnd(ratio(*intervals["moving"])),
        "counter_rest": rnd(counter_rate.get("rest", (None,))[0]),
        "counter_moving": rnd(counter_rate.get("moving", (None,))[0]),
        "counter_idle": rnd(counter_rate.get("idle", (None,))[0]),
        "jitter_rest_s": rnd(rest_time, 1),
        "jitter_rms": rnd(math.sqrt(sum(r * r for r in jitter_radii) / len(jitter_radii)) if jitter_radii else None),
        "jitter_p95": rnd(pct(jitter_radii, 0.95)),
        "dropouts": n_drop,
        "dropouts_corner": n_corner,
        "dropouts_near_column": sum(1 for d in dropouts if d["near_column"]),
        "dropouts_rest": sum(1 for d in dropouts if d["phase"] == "rest"),
        "dropouts_one_read": sum(1 for d in dropouts if d["pattern"] == "status0"),
        "dropout_ms_p50": rnd(pct(ms, 0.5), 1),
        "dropout_ms_p90": rnd(pct(ms, 0.9), 1),
        "dropout_ms_max": rnd(max(ms), 1) if ms else None,
        "dropouts_over_110ms": sum(1 for v in ms if v > 110),
        "dropouts_over_150ms": sum(1 for v in ms if v > 150),
        "dropouts_over_200ms": sum(1 for v in ms if v > 200),
        "dropout_reads_max": max((d["reads"] for d in dropouts), default=0),
        "relanding_jump_p50": rnd(pct([d["jump"] for d in dropouts], 0.5), 1),
        "path_moving_mm": rnd(path_mm, 1),
        "corner_crossings": crossings,
        "corner_crossings_moving": crossings_moving,
        "dropouts_per_crossing": rnd(ratio(n_drop, crossings), 3),
        "corner_dropouts_per_crossing": rnd(ratio(n_corner, crossings), 3),
        "dropouts_per_100mm": rnd(ratio(n_drop * 100.0, path_mm), 3),
        "snaps": len(snap_list),
        "snaps_ratio": snaps_ratio,
        "snaps_jump": snaps_jump,
        "steps_over_40_after_unpressed": steps_big_lift,
        "steps_over_40_without_unpressed": steps_big_nolift,
        "lifts": len(lifts),
        "ambiguous_lifts": [rnd(g / 1e6, 0) for g in lifts if g < AMBIGUOUS_LIFT_NS],
        "x_min": min((r[3] for r in pressed), default=None),
        "x_max": max((r[3] for r in pressed), default=None),
        "y_min": min((r[4] for r in pressed), default=None),
        "y_max": max((r[4] for r in pressed), default=None),
        "dropout_list": dropouts,
        "snap_list": snap_list,
    }


TABLE = [
    ("run", lambda r: r["name"].replace("sweep-", "")[:44], 44),
    ("rate", lambda r: r["rate"], 6),
    ("rest", lambda r: r["rate_rest"], 6),
    ("move", lambda r: r["rate_moving"], 6),
    ("cnt_r", lambda r: r["counter_rest"], 6),
    ("cnt_m", lambda r: r["counter_moving"], 6),
    ("jit", lambda r: r["jitter_rms"], 5),
    ("jit95", lambda r: r["jitter_p95"], 5),
    ("drop", lambda r: r["dropouts"], 4),
    ("crn", lambda r: r["dropouts_corner"], 4),
    ("cross", lambda r: r["corner_crossings"], 5),
    ("d/x", lambda r: r["dropouts_per_crossing"], 6),
    ("d/100mm", lambda r: r["dropouts_per_100mm"], 7),
    ("ms50", lambda r: r["dropout_ms_p50"], 6),
    ("snap", lambda r: r["snaps"], 4),
    (">40u", lambda r: r["steps_over_40_after_unpressed"], 4),
    (">40n", lambda r: r["steps_over_40_without_unpressed"], 4),
    ("x", lambda r: f"{r['x_min']}-{r['x_max']}", 7),
    ("y", lambda r: f"{r['y_min']}-{r['y_max']}", 7),
]


def fmt(v, width):
    s = "-" if v is None else (f"{v:g}" if isinstance(v, float) else str(v))
    return s.rjust(width) if width < 40 else s.ljust(width)


def print_table(rows, out):
    out.write(" ".join(fmt(h, w) for h, _, w in TABLE) + "\n")
    for r in rows:
        out.write(" ".join(fmt(f(r), w) for _, f, w in TABLE) + "\n")


COMPARE = [
    ("rate", "mean", "rate"),
    ("rate_rest", "mean", "rate_rest"),
    ("rate_moving", "mean", "rate_moving"),
    ("counter_rest", "mean", "counter_rest"),
    ("counter_moving", "mean", "counter_moving"),
    ("jitter_rms", "mean", "jitter_rms"),
    ("jitter_p95", "mean", "jitter_p95"),
    ("dropouts", "mean", "dropouts"),
    ("dropouts_per_crossing", "pooled", ("dropouts", "corner_crossings")),
    ("corner_dropouts_per_crossing", "pooled", ("dropouts_corner", "corner_crossings")),
    ("dropouts_per_100mm", "pooled", ("dropouts", "path_moving_mm", 100.0)),
    ("corner_share", "pooled", ("dropouts_corner", "dropouts")),
    ("dropout_ms_p50", "mean", "dropout_ms_p50"),
    ("snaps", "mean", "snaps"),
    ("steps_over_40_after_unpressed", "mean", "steps_over_40_after_unpressed"),
    ("steps_over_40_without_unpressed", "mean", "steps_over_40_without_unpressed"),
]


def group_value(runs, kind, key):
    if kind == "mean":
        vals = [r[key] for r in runs if r[key] is not None]
        return statistics.mean(vals) if vals else None
    num = sum(r[key[0]] or 0 for r in runs)
    den = sum(r[key[1]] or 0 for r in runs)
    scale = key[2] if len(key) > 2 else 1.0
    return num * scale / den if den else None


def per_run(r, kind, key):
    if kind == "mean":
        return r[key]
    scale = key[2] if len(key) > 2 else 1.0
    return ratio((r[key[0]] or 0) * scale, r[key[1]] or 0)


def bootstrap(a, b, kind, key, resamples, rng):
    diffs = []
    for _ in range(resamples):
        sa = [rng.choice(a) for _ in a]
        sb = [rng.choice(b) for _ in b]
        va, vb = group_value(sa, kind, key), group_value(sb, kind, key)
        if va is not None and vb is not None:
            diffs.append(vb - va)
    if not diffs:
        return None, None
    diffs.sort()
    return diffs[int(0.025 * (len(diffs) - 1))], diffs[int(0.975 * (len(diffs) - 1))]


def compare(a, b, labels, resamples, seed, out):
    rng = random.Random(seed)
    la, lb = labels
    out.write(f"{la}: {len(a)} runs ({', '.join(r['clock'] or r['name'] for r in a)})\n")
    out.write(f"{lb}: {len(b)} runs ({', '.join(r['clock'] or r['name'] for r in b)})\n")
    out.write(f"bootstrap over runs, {resamples} resamples, seed {seed}; difference = {lb} - {la}\n\n")
    head = f"{'metric':32} {la:>8} {lb:>8} {'diff':>8} {'95% CI':>20} {'diff %':>8}  per-run {la} | per-run {lb}\n"
    out.write(head)
    result = []
    for name, kind, key in COMPARE:
        va, vb = group_value(a, kind, key), group_value(b, kind, key)
        lo, hi = bootstrap(a, b, kind, key, resamples, rng)
        diff = None if va is None or vb is None else vb - va
        pc = None if diff is None or not va else 100.0 * diff / va
        ra = [rnd(per_run(r, kind, key), 3) for r in a]
        rb = [rnd(per_run(r, kind, key), 3) for r in b]
        ci = "-" if lo is None else f"[{lo:.3g}, {hi:.3g}]"
        out.write(f"{name:32} {fmt(rnd(va, 3), 8)} {fmt(rnd(vb, 3), 8)} {fmt(rnd(diff, 3), 8)} {ci:>20} "
                  f"{fmt(rnd(pc, 1), 8)}  {' '.join(fmt(v, 0) for v in ra)} | {' '.join(fmt(v, 0) for v in rb)}\n")
        result.append({"metric": name, "kind": kind, la: rnd(va, 4), lb: rnd(vb, 4), "diff": rnd(diff, 4),
                       "ci_low": rnd(lo, 4), "ci_high": rnd(hi, 4), "diff_percent": rnd(pc, 2),
                       "runs_" + la: ra, "runs_" + lb: rb})
    return result


def main():
    ap = argparse.ArgumentParser(description="Touch metrics from touchprobe captures; definitions in metrics.md")
    ap.add_argument("files", nargs="*")
    ap.add_argument("--a", nargs="+", default=[])
    ap.add_argument("--b", nargs="+", default=[])
    ap.add_argument("--labels", nargs=2, default=["A", "B"])
    ap.add_argument("--jsonl")
    ap.add_argument("--json-out")
    ap.add_argument("--resamples", type=int, default=10000)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--mm-per-unit", type=float, default=0.16)
    ap.add_argument("--no-table", action="store_true")
    args = ap.parse_args()
    if args.a or args.b:
        if not (args.a and args.b):
            ap.error("--a and --b are both required for a comparison")
        a = [analyse(p, args.mm_per_unit) for p in args.a]
        b = [analyse(p, args.mm_per_unit) for p in args.b]
        if not args.no_table:
            print_table(a + b, sys.stdout)
            sys.stdout.write("\n")
        result = compare(a, b, args.labels, args.resamples, args.seed, sys.stdout)
        if args.json_out:
            with open(args.json_out, "w") as f:
                json.dump(result, f, indent=1)
        rows = a + b
    else:
        if not args.files:
            ap.error("no capture files")
        rows = [analyse(p, args.mm_per_unit) for p in args.files]
        if not args.no_table:
            print_table(rows, sys.stdout)
    if args.jsonl:
        with open(args.jsonl, "w") as f:
            for r in rows:
                f.write(json.dumps(r) + "\n")


if __name__ == "__main__":
    main()

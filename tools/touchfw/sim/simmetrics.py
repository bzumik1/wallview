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


def extract_pr24(root, branch, dest):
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
    tool, files = extract_pr24(root, branch, dest)
    jl = os.path.join(dest, "touchmetrics.jsonl")
    subprocess.run([sys.executable, "-B", "-I", tool, "--no-table", "--jsonl", jl] + files, check=True,
                   cwd=dest, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
    with open(jl) as f:
        theirs = [json.loads(line) for line in f]
    failures = []
    if len(theirs) != len(files):
        failures.append(f"row count {len(theirs)} against {len(files)} files")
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
        print(f"captures {len(files)}, fields per capture {fields}, mismatching captures {len(failures)}")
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
                with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as tmp:
                    tmp.write("\n".join(record_to_touchprobe(text_lines(p))) + "\n")
                row = analyse_file(tmp.name, args.mm_per_unit)
                os.unlink(tmp.name)
                row["name"] = capture_names(p)[0]
            else:
                row = analyse_file(p, args.mm_per_unit)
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

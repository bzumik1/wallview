import argparse
import json
import statistics

ROW_PITCH = 480 / 13
COL_PITCH = 60
PRESENT_D = 12
SHARE15 = 0.7
LEAD = 3.0
ON = 10.0
OFF = 3.0
HOLDS = 5
EDGE_IN = 1.8
EDGE_OUT = 0.2
LEAD_TOL = 0.5
LIFT_SETTLE = 1.5
MIN_IDLE = 5
COL_CENTRE = 10.0
COL_BOUNDARY = 10.0
ROW_CENTRE = ROW_PITCH / 4
IDS = ("P-F1-1b", "P-F1-2b")


def record(path):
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
            elif t0 is not None and f[0] == "P" and f[1] in ("1", "5") and len(f) >= 8 and f[6] == "270":
                b = bytes.fromhex(f[7])
                if len(b) != 270:
                    continue
                if f[1] == "5":
                    v = [(b[i] | b[104 + i] << 8) - (65536 if b[104 + i] & 0x80 else 0) for i in range(104)]
                else:
                    v = list(b[:104])
                out.append((f[1], (int(f[2]) - t0) / 1e9, v))
    return out


def node_xy(i):
    r, c = divmod(i, 8)
    return (c + 0.5) * COL_PITCH, (r + 0.5) * ROW_PITCH


def centroid(v):
    a = [abs(x) for x in v]
    pk = max(range(104), key=lambda i: a[i])
    if a[pk] < PRESENT_D:
        return None
    pr, pc = divmod(pk, 8)
    sw = sx = sy = 0.0
    for r in range(max(0, pr - 2), min(13, pr + 3)):
        for c in range(max(0, pc - 2), min(8, pc + 3)):
            w = a[r * 8 + c] - 0.3 * a[pk]
            if w > 0:
                nx, ny = node_xy(r * 8 + c)
                sw += w
                sx += w * nx
                sy += w * ny
    return sx / sw, sy / sw


def nearest5(d5, t):
    return min(d5, key=lambda d: abs(d[0] - t))[1] if d5 else None


def quiet(d5, t):
    v = nearest5(d5, t)
    return v is not None and max(abs(x) for x in v) < PRESENT_D


def hold_window(k):
    t = LEAD + k * (ON + OFF)
    return t + EDGE_IN, t + ON - EDGE_OUT


def gap_window(k):
    t = LEAD + k * (ON + OFF) + ON
    return t + LIFT_SETTLE, t + OFF - LEAD_TOL


def idle_reference(d1, d5):
    lead = [v for t, v in d1 if t < LEAD - LEAD_TOL and quiet(d5, t)]
    src = "lead"
    if len(lead) < MIN_IDLE:
        gaps = [gap_window(k) for k in range(HOLDS - 1)]
        lead += [v for t, v in d1 if any(w[0] <= t <= w[1] for w in gaps) and quiet(d5, t)]
        src = "lead and off gaps"
    if len(lead) < MIN_IDLE:
        return None, "%d quiet mode-1 dumps in the hands-off windows" % len(lead)
    return [statistics.fmean(v[i] for v in lead) for i in range(104)], "%s, %d dumps" % (src, len(lead))


def classify(x, y):
    dc = abs(x - (int(x // COL_PITCH) + 0.5) * COL_PITCH)
    dr = abs(y - (int(y // ROW_PITCH) + 0.5) * ROW_PITCH)
    if dr > ROW_CENTRE:
        return None
    if dc <= COL_CENTRE:
        return "centre"
    if COL_PITCH / 2 - dc <= COL_BOUNDARY:
        return "boundary"
    return None


def holds(path):
    rec = record(path)
    d1 = [(t, v) for m, t, v in rec if m == "1"]
    d5 = [(t, v) for m, t, v in rec if m == "5"]
    ref, why = idle_reference(d1, d5)
    out = []
    if ref is None:
        return None, why, out
    for k in range(HOLDS):
        w = hold_window(k)
        h5 = [v for t, v in d5 if w[0] <= t <= w[1]]
        h1 = [v for t, v in d1 if w[0] <= t <= w[1]]
        cs = [c for c in (centroid(v) for v in h5) if c is not None]
        if not h5 or not h1 or len(cs) < SHARE15 * len(h5):
            continue
        x = statistics.median(c[0] for c in cs)
        y = statistics.median(c[1] for c in cs)
        cls = classify(x, y)
        if cls is None:
            continue
        r = min(12, int(y // ROW_PITCH))
        if cls == "centre":
            nodes = [r * 8 + min(7, int(x // COL_PITCH))]
        else:
            c = min(6, max(0, round(x / COL_PITCH) - 1))
            nodes = [r * 8 + c, r * 8 + c + 1]
        raw = statistics.fmean(abs(statistics.fmean(v[n] for v in h1) - ref[n]) for n in nodes)
        post = statistics.fmean(abs(statistics.fmean(v[n] for v in h5)) for n in nodes)
        out.append({"hold": k + 1, "class": cls, "x": x, "y": y, "nodes": nodes, "raw": raw, "post": post})
    return ref, why, out


def band(x, lo, hi=None):
    return "hit" if x >= lo and (hi is None or x <= hi) else "miss"


def describe(h):
    return "hold %d %s (%.0f,%.0f) raw %.1f post %.1f" % (h["hold"], h["class"], h["x"], h["y"], h["raw"], h["post"])


def f1_1(firm):
    ref, why, hs = firm
    if ref is None:
        return "firm: no idle reference (%s)" % why, "not measured"
    cen = [h["raw"] for h in hs if h["class"] == "centre"]
    bnd = [h["raw"] for h in hs if h["class"] == "boundary"]
    meas = "firm idle %s; %s" % (why, "; ".join(describe(h) for h in hs) or "no classified hold")
    if not cen or not bnd or statistics.median(cen) <= 0:
        return meas, "not measured"
    q = statistics.median(bnd) / statistics.median(cen)
    return "%s; boundary/centre %.3f" % (meas, q), band(q, 0.45, 0.75)


def f1_2(light, firm):
    parts, outs = [], []
    for name, data, cls, lo, hi in (("light", light, "boundary", 0.60, 0.85), ("firm", firm, "centre", 0.95, None)):
        ref, why, hs = data
        if ref is None:
            parts.append("%s: no idle reference (%s)" % (name, why))
            outs.append("not measured")
            continue
        qs = [h["post"] / h["raw"] for h in hs if h["class"] == cls and h["raw"] > 0]
        if not qs:
            parts.append("%s %s: no hold in class (idle %s)" % (name, cls, why))
            outs.append("not measured")
            continue
        q = statistics.median(qs)
        parts.append("%s %s: post/raw %.3f over %d holds (idle %s)" % (name, cls, q, len(qs), why))
        outs.append(band(q, lo, hi))
    decided = [o for o in outs if o != "not measured"]
    if not decided:
        return "; ".join(parts), "not measured"
    out = "miss" if "miss" in decided else "hit"
    if len(decided) < len(outs):
        out += " (one clause not measured)"
    return "; ".join(parts), out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--signal", required=True)
    ap.add_argument("--light", required=True)
    ap.add_argument("--firm", required=True)
    a = ap.parse_args()
    with open(a.signal) as fh:
        ids = {e["id"] for e in json.load(fh)["entries"]}
    light, firm = holds(a.light), holds(a.firm)
    for eid, (meas, outc) in zip(IDS, (f1_1(firm), f1_2(light, firm))):
        print("%s | %s | %s" % (eid, meas, outc if eid in ids else "not in the signal file"))


if __name__ == "__main__":
    main()

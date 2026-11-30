#!/usr/bin/env python3
import glob
import json
import math
import os
import statistics
import struct
import sys

EV_SYN, EV_ABS = 0, 3
ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID = 0x2F, 0x35, 0x36, 0x39


def pct(values, p):
    if not values:
        return float("nan")
    values = sorted(values)
    return values[min(len(values) - 1, int(p * (len(values) - 1) + 0.5))]


def moves(events):
    return [e for e in events if e[0] in ("move", "down", "up")]


def steps(events):
    out = []
    prev = None
    for kind, t, x, y in events:
        if kind == "down":
            prev = (t, x, y)
            continue
        if prev and kind in ("move", "up"):
            out.append((t - prev[0], math.hypot(x - prev[1], y - prev[2]), x - prev[1], y - prev[2]))
        prev = (t, x, y) if kind != "up" else None
    return out


def still_metrics(task):
    pts = [(x, y) for k, t, x, y in task["events"] if k in ("down", "move")]
    if len(pts) < 2:
        return {}
    cx = statistics.mean(p[0] for p in pts)
    cy = statistics.mean(p[1] for p in pts)
    dev = [math.hypot(x - cx, y - cy) for x, y in pts]
    return {"jitter_rms": round(math.sqrt(sum(d * d for d in dev) / len(dev)), 2), "jitter_max": round(max(dev), 2),
            "moves": sum(1 for e in task["events"] if e[0] == "move"), "downs": task.get("downs", 0)}


def small_metrics(task):
    out = []
    for tr in task["tries"]:
        ev = tr["events"]
        down = next((e for e in ev if e[0] == "down"), None)
        if not down:
            continue
        mv = [e for e in ev if e[0] == "move"]
        first = next((e for e in mv if math.hypot(e[2] - down[2], e[3] - down[3]) >= 0.5), None)
        sign = 1 if tr["target"] > 0 else -1
        st = steps(ev)
        back = sum(1 for dt, d, dx, dy in st if dx * sign < -0.5)
        out.append({"error": round(abs(tr["end"] - tr["target"]), 2), "drift_y": round(abs(tr["endY"]), 2),
                    "first_move_ms": round(first[1] - down[1], 1) if first else None,
                    "first_step": round(math.hypot(first[2] - down[2], first[3] - down[3]), 2) if first else None,
                    "max_step": round(max((s[1] for s in st), default=0), 2), "back_steps": back,
                    "downs": sum(1 for e in ev if e[0] == "down")})
    agg = lambda key: round(statistics.mean([o[key] for o in out if o[key] is not None]), 2) if any(o[key] is not None for o in out) else None
    return {"tries": out, "error_mean": agg("error"), "first_move_ms_mean": agg("first_move_ms"),
            "back_steps_sum": sum(o["back_steps"] for o in out), "extra_downs": sum(o["downs"] - 1 for o in out)}


def circles_metrics(task):
    ev = task["events"]
    st = [s for s in steps(ev) if s[0] > 0]
    sizes = [s[1] for s in st]
    gaps = [s[0] for s in st]
    med = pct(sizes, 0.5)
    return {"downs": sum(1 for e in ev if e[0] == "down"), "step_p50": round(med, 2), "step_p95": round(pct(sizes, 0.95), 2),
            "step_max": round(max(sizes, default=0), 2), "big_steps": sum(1 for s in sizes if med and s > 3 * med),
            "gap_p50_ms": round(pct(gaps, 0.5), 1), "gap_p95_ms": round(pct(gaps, 0.95), 1),
            "stalls_40ms": sum(1 for g in gaps if g > 40)}


def slider_metrics(task):
    out = []
    for tr in task["tries"]:
        ev = tr["events"]
        xs = [e[2] for e in ev if e[0] in ("down", "move")]
        rev = 0
        for i in range(2, len(xs)):
            if (xs[i] - xs[i - 1]) * (xs[i - 1] - xs[i - 2]) < 0 and abs(xs[i] - xs[i - 1]) > 0.5:
                rev += 1
        out.append({"error": abs(tr["value"] - tr["target"]), "ms": tr["ms"], "reversals": rev,
                    "touches": sum(1 for e in ev if e[0] == "down")})
    return {"tries": out, "error_mean": round(statistics.mean(o["error"] for o in out), 2) if out else None,
            "ms_mean": round(statistics.mean(o["ms"] for o in out)) if out else None}


def fling_metrics(task):
    ev = task["events"]
    downs = [e for e in ev if e[0] == "down"]
    ups = [e for e in ev if e[0] == "up"]
    quick = 0
    for u in ups:
        if any(0 < d[1] - u[1] < 150 for d in downs):
            quick += 1
    sc = task.get("scrolls", [])
    gaps = [b[0] - a[0] for a, b in zip(sc, sc[1:]) if b[1] != a[1]]
    return {"downs": len(downs), "down_within_150ms_of_up": quick, "scroll_gap_p50_ms": round(pct(gaps, 0.5), 1),
            "scroll_gap_p95_ms": round(pct(gaps, 0.95), 1), "scroll_gaps_over_34ms": sum(1 for g in gaps if g > 34)}


def raw_events(path):
    out = []
    if not os.path.exists(path):
        return out
    data = open(path, "rb").read()
    for i in range(0, len(data) - 23, 24):
        sec, usec, typ, code, value = struct.unpack_from("<qqHHi", data, i)
        out.append((sec + usec / 1e6, typ, code, value))
    return out


def raw_frames(events):
    frames, cur, slot, track = [], {}, 0, {}
    for t, typ, code, value in events:
        if typ == EV_ABS and code == ABS_MT_SLOT:
            slot = value
        elif typ == EV_ABS and code == ABS_MT_TRACKING_ID:
            track[slot] = value
            cur["id%d" % slot] = value
        elif typ == EV_ABS and code in (ABS_MT_POSITION_X, ABS_MT_POSITION_Y):
            cur[("x" if code == ABS_MT_POSITION_X else "y") + str(slot)] = value
        elif typ == EV_SYN and code == 0:
            frames.append((t, dict(cur), {k: v for k, v in track.items()}))
            cur = {}
    return frames


def raw_round(frames, start, end):
    fr = [f for f in frames if start <= f[0] < end]
    times = [f[0] for f in fr]
    gaps = [(b - a) * 1000 for a, b in zip(times, times[1:]) if (b - a) < 0.2]
    lifts = 0
    false_lifts = 0
    last_up = None
    for t, cur, track in fr:
        if cur.get("id0") == -1:
            lifts += 1
            last_up = t
        elif "id0" in cur and cur["id0"] >= 0 and last_up is not None and t - last_up < 0.15:
            false_lifts += 1
    return {"frames": len(fr), "frame_gap_p50_ms": round(pct(gaps, 0.5), 1), "frame_gap_p95_ms": round(pct(gaps, 0.95), 1),
            "lifts": lifts, "relanded_within_150ms": false_lifts}


def markers(path):
    out = []
    if os.path.exists(path):
        for line in open(path):
            t, _, text = line.strip().partition(" ")
            out.append((float(t), text))
    return out


def main():
    d = sys.argv[1]
    session = sys.argv[2] if len(sys.argv) > 2 else sorted(os.path.basename(p).split("-round")[0] for p in glob.glob(os.path.join(d, "*-round*.json")))[-1]
    rounds = sorted(glob.glob(os.path.join(d, session + "-round*.json")), key=lambda p: int(p.split("round")[-1].split(".")[0]))
    frames = raw_frames(raw_events(os.path.join(d, "raw.bin")))
    mk = markers(os.path.join(d, "markers"))
    table = []
    for p in rounds:
        r = json.load(open(p))
        i = r["round"]
        if mk and all(s == "round" for _, s in mk):
            seq = [t for t, _ in mk]
            st, en = seq[12 * i:12 * i + 1], seq[12 * i + 11:12 * i + 12]
        else:
            st = [t for t, s in mk if s.startswith(f"round {i} start")]
            en = [t for t, s in mk if s == f"round {i} end"]
        row = {"label": r["label"], "preset": r["preset"], "score": r.get("score"),
               "still": still_metrics(r["tasks"]["still"]), "small": small_metrics(r["tasks"]["small"]),
               "circles": circles_metrics(r["tasks"]["circles"]), "slider": slider_metrics(r["tasks"]["slider"]),
               "fling": fling_metrics(r["tasks"]["fling"])}
        if st and en:
            row["raw"] = raw_round(frames, st[-1], en[-1])
        table.append(row)
    for row in table:
        print(f"== {row['label']} {row['preset']} score {row['score']}")
        print("  still  ", row["still"])
        s = row["small"]
        print("  small  ", {k: s[k] for k in s if k != "tries"})
        for t in s["tries"]:
            print("         ", t)
        print("  circles", row["circles"])
        sl = row["slider"]
        print("  slider ", {k: sl[k] for k in sl if k != "tries"}, sl["tries"])
        print("  fling  ", row["fling"])
        if "raw" in row:
            print("  raw    ", row["raw"])
    json.dump(table, open(os.path.join(d, session + "-summary.json"), "w"), indent=1)


if __name__ == "__main__":
    main()

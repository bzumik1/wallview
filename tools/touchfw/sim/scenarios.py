#!/usr/bin/env python3
import argparse
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from stimulus import PITCH_X, PITCH_Y, load_params, node_x, node_y, uniform

MS = 1_000_000
S = 1_000_000_000
SETTLE_NS = 600 * MS
TAIL_NS = 500 * MS
ROW5 = node_y(5)
T1 = (node_x(3), ROW5)
T2 = (4 * PITCH_X, ROW5)
T3 = (node_x(3), 6 * PITCH_Y)
T4 = (4 * PITCH_X, 6 * PITCH_Y)
T5 = (node_x(7), ROW5)
GAP_SLOT = 53
GAP_SLOT_PALM = 101
GAP_FIRST_FRAME = 120
GAP_KS = tuple(range(1, 13))
GAP_TAIL_FRAMES = 40
GAP_FRAME_BOUND_MS = 25
GAP_A_VALUE = 80.0
GAP_C_SHIFT = (200.0, 150.0)
GAP_D_RHO, GAP_D_AMP = 220.0, 120.0
GAP_RESTING = ("a", "b", "c", "d")


def mm_s(v, params=None):
    return v / (params or load_params())["mm_per_unit"]


def ramp(t, t0, t1, on, off):
    if t < t0 or t > t1:
        return 0.0
    if on > 0 and t < t0 + on:
        return 0.5 - 0.5 * math.cos(math.pi * (t - t0) / on)
    if off > 0 and t > t1 - off:
        return 0.5 - 0.5 * math.cos(math.pi * (t1 - t) / off)
    return 1.0


class Path:
    def __init__(self, x, y):
        self.segs = []
        self.x, self.y = x, y
        self.dur = 0

    def hold(self, dur_ns):
        self.segs.append(("hold", self.dur, dur_ns, self.x, self.y, self.x, self.y, None))
        self.dur += dur_ns
        return self

    def line(self, x, y, speed):
        d = math.hypot(x - self.x, y - self.y)
        dur = max(1, int(round(d / speed * S)))
        self.segs.append(("line", self.dur, dur, self.x, self.y, x, y, None))
        self.dur += dur
        self.x, self.y = x, y
        return self

    def circle(self, cx, cy, radius, period_ns, laps, phase=0.0):
        dur = int(round(period_ns * laps))
        self.segs.append(("circle", self.dur, dur, cx, cy, radius, period_ns, phase))
        self.dur += dur
        self.x = cx + radius * math.cos(phase + 2 * math.pi * laps)
        self.y = cy + radius * math.sin(phase + 2 * math.pi * laps)
        return self

    def at(self, t):
        if not self.segs:
            return self.x, self.y
        seg = self.segs[-1]
        for cand in self.segs:
            if t < cand[1] + cand[2]:
                seg = cand
                break
        kind, t0, dur, a, b, c, d, e = seg
        u = min(max((t - t0) / dur, 0.0), 1.0) if dur else 1.0
        if kind == "hold":
            return a, b
        if kind == "line":
            return a + (c - a) * u, b + (d - b) * u
        ang = e + 2 * math.pi * min(t - t0, dur) / d
        return a + c * math.cos(ang), b + c * math.sin(ang)


class Track:
    def __init__(self, fid, start_ns, path, amp, on_ms=10, off_ms=10, sigma=None, shape="gaussian", rho=None,
                 clamp_ok=False, amp_fn=None):
        self.fid, self.start, self.path, self.amp = fid, start_ns, path, amp
        self.on, self.off = on_ms * MS, off_ms * MS
        self.sigma, self.shape, self.rho, self.clamp_ok, self.amp_fn = sigma, shape, rho, clamp_ok, amp_fn

    @property
    def end(self):
        return self.start + self.path.dur

    def state(self, t):
        k = ramp(t, self.start, self.end, self.on, self.off)
        if k <= 0:
            return None
        x, y = self.path.at(t - self.start)
        a = self.amp_fn(t - self.start) if self.amp_fn else self.amp
        f = {"id": self.fid, "x": x, "y": y, "amp": a * k, "shape": self.shape, "clamp_ok": self.clamp_ok}
        if self.sigma is not None:
            f["sigma"] = self.sigma
        if self.rho is not None:
            f["rho"] = self.rho
        return f


class Gap:
    def __init__(self, fid, first_frame, k, variant):
        self.fid, self.first, self.k, self.variant = fid, first_frame, k, variant

    def frames(self):
        return range(self.first, self.first + self.k)


class Scenario:
    def __init__(self, sid, title, exposes, seeds=(1,)):
        self.sid, self.title, self.exposes, self.seeds = sid, title, exposes, tuple(seeds)
        self.tracks = []
        self.gaps = {}
        self.gap_list = []
        self.noise_fns = []
        self.drift = None
        self.image_variants = []
        self.host = "touchprobe-level"
        self.requires = None
        self.duration_ns = SETTLE_NS + TAIL_NS
        self.notes = []
        self.pairs = []

    def add(self, track):
        self.tracks.append(track)
        self.duration_ns = max(self.duration_ns, track.end + TAIL_NS)
        return track

    def add_gap(self, gap):
        self.gap_list.append(gap)
        for f in gap.frames():
            self.gaps[(gap.fid, f)] = gap

    def noise_at(self, t_ns):
        out = {}
        for fn in self.noise_fns:
            out.update(fn(t_ns))
        return out

    def drift_rate(self, r, c, seed):
        if not self.drift:
            return 0.0
        rate, spread = self.drift
        return rate * (1.0 + spread * (2 * uniform(seed, "drift", r, c) - 1))

    def fingers_at(self, t_ns, frame_seq):
        fingers, pattern = [], None
        for tr in self.tracks:
            f = tr.state(t_ns)
            if f is None:
                continue
            gap = self.gaps.get((tr.fid, frame_seq)) if frame_seq is not None else None
            if gap is not None:
                f, pat = apply_gap(gap, f, frame_seq)
                if pat:
                    pattern = dict(pattern or {})
                    pattern.update(pat)
                if f is None:
                    continue
            fingers.append(f)
        return fingers, pattern

    def describe(self):
        return {
            "id": self.sid,
            "title": self.title,
            "exposes": self.exposes,
            "duration_s": round(self.duration_ns / S, 3),
            "tracks": len(self.tracks),
            "gaps": len(self.gap_list),
            "frame_keyed": bool(self.gap_list),
            "seeds": list(self.seeds),
            "image_variants": self.image_variants,
            "host": self.host,
            "requires": self.requires,
            "notes": self.notes,
        }


def nearest_node(x, y):
    c = min(7, max(0, int(x // PITCH_X)))
    r = min(12, max(0, int(y // PITCH_Y)))
    return r, c


def apply_gap(gap, f, frame_seq):
    mid = gap.first + gap.k // 2
    v = gap.variant
    if v == "0":
        return None, None
    if v == "a":
        r, c = nearest_node(f["x"], f["y"])
        r = min(r, 11)
        c = min(c, 6)
        return None, {(r, c + 1): GAP_A_VALUE, (r + 1, c): GAP_A_VALUE}
    if v == "b":
        return (f if frame_seq == mid else None), None
    if v == "c":
        g = dict(f)
        g["x"] = f["x"] + GAP_C_SHIFT[0] if f["x"] < 240 else f["x"] - GAP_C_SHIFT[0]
        g["y"] = f["y"] + GAP_C_SHIFT[1] if f["y"] < 240 else f["y"] - GAP_C_SHIFT[1]
        return g, None
    if v == "d":
        if frame_seq != mid:
            return None, None
        g = dict(f)
        g.update({"rho": GAP_D_RHO, "amp": GAP_D_AMP, "shape": "disc"})
        return g, None
    raise ValueError(v)


def tap_track(fid, t, x, y, contact_ms, amp=140, on_ms=8, off_ms=8):
    return Track(fid, t, Path(x, y).hold(int(contact_ms * MS)), amp, on_ms, off_ms)


def s00(params, noisy=False):
    sc = Scenario("S00.m3" if noisy else "S00", "idle" + (", ambient mains and white noise raised" if noisy else ""),
                  "false touches (gate 0), idle period, listen statistics")
    sc.duration_ns = SETTLE_NS + 10 * S
    if noisy:
        sc.noise_fns.append(lambda t: {"m_ambient": 3.0, "sigma_w_scale": 2.0})
        sc.notes.append("absolute values, independent of the priors: ambient mains 3 counts in every node and listen "
                        "column, white noise x2; finger-coupled mains needs a finger and has no effect in idle")
    return sc


def s01_single(params):
    sc = Scenario("S01.single", "single taps", "touch-down latency, shortest reported tap")
    pos = [T1, T2, T4, T3]
    t = SETTLE_NS
    for i in range(20):
        contact = 40 + (110 * i) // 19
        x, y = pos[i % 4]
        sc.add(tap_track(i + 1, t, x, y, contact))
        t += int((contact + 400) * MS)
    return sc


def s01_double(params, apart=0.0, offs=range(20, 125, 5), phases=20, sid="S01.double"):
    sc = Scenario(sid, "double taps" + (f" {int(apart)} units apart" if apart else " at one place"),
                  "H8 separation off-time over lift phase")
    t = SETTLE_NS
    fid = 1
    for off in offs:
        for p in range(phases):
            jitter = int(12 * MS * uniform(7, sid, off, p))
            t0 = t + jitter
            a = sc.add(tap_track(fid, t0, T1[0], T1[1], 60))
            b = sc.add(tap_track(fid + 1, t0 + int((60 + off) * MS), T1[0] + apart, T1[1], 60))
            sc.pairs.append((a, b, off))
            fid += 2
            t = t0 + int((120 + off + 350) * MS)
    sc.notes.append("off-time = time between the end of the first contact and the start of the second; lift phase drawn uniformly over 0-12 ms")
    return sc


def s01_fast(params):
    sc = Scenario("S01.fast", "fast repeated taps", "repeated taps at 5 Hz on one place")
    t = SETTLE_NS
    for i in range(50):
        sc.add(tap_track(i + 1, t, T1[0], T1[1], 80))
        t += 200 * MS
    return sc


HOLD_POSITIONS = [
    ("node centre", T1), ("column boundary", T2), ("row boundary", T3), ("four-node corner", T4),
    ("x 450", T5), ("x 15", (15.0, ROW5)), ("y 18", (node_x(3), 18.0)), ("y 462", (node_x(3), 462.0)),
    ("corner top left", (15.0, 18.0)), ("corner top right", (465.0, 18.0)),
    ("corner bottom left", (15.0, 462.0)), ("corner bottom right", (465.0, 462.0)),
]


def s02(params):
    sc = Scenario("S02", "holds", "jitter, rate, rest dropouts, marked rows against position, cb_edge on both axes")
    t = SETTLE_NS
    fid = 1
    for name, (x, y) in HOLD_POSITIONS:
        for amp in (60, 120, 180):
            sc.add(Track(fid, t, Path(x, y).hold(8 * S), amp))
            fid += 1
            t += 8 * S + 500 * MS
    sc.add(Track(fid, t, Path(*T1).hold(8 * S), 200, clamp_ok=True))
    sc.notes.append("last hold: labelled clamp case, amplitude 200 not capped at the baseline")
    return sc


def per_lap_amp(seed_key, period_ns, lo, hi, blend_ns=100 * MS):
    def level(lap):
        return lo + (hi - lo) * uniform(seed_key, lap)

    def fn(t):
        lap = int(t // period_ns)
        a = level(lap)
        if lap == 0:
            return a
        w = min(1.0, (t - lap * period_ns) / blend_ns)
        return level(lap - 1) + (a - level(lap - 1)) * w

    return fn


def s03(params, period_s=2.0, laps=10, sid="S03", title="slow circles"):
    sc = Scenario(sid, title, "corner crossings, dropouts per crossing" if sid == "S03" else "rate while moving, extrapolation, smoothing lag")
    period = int(period_s * S)
    p = Path(340.0, 240.0).circle(240.0, 240.0, 100.0, period, laps)
    sc.add(Track(1, SETTLE_NS, p, 0, 20, 20, amp_fn=per_lap_amp(sid, period, 80, 150)))
    return sc


def s05(params):
    sc = Scenario("S05", "strokes", "ripple across columns (G-TRK-8), position error, boundary misses")
    lines = [("row centre", (40.0, ROW5), (440.0, ROW5)), ("row boundary", (40.0, 6 * PITCH_Y), (440.0, 6 * PITCH_Y)),
             ("column centre", (node_x(3), 30.0), (node_x(3), 450.0)), ("column boundary", (4 * PITCH_X, 30.0), (4 * PITCH_X, 450.0))]
    t = SETTLE_NS
    fid = 1
    for _, a, b in lines:
        for v in (50, 150, 400):
            for amp in (80, 140):
                p = Path(*a).hold(100 * MS).line(b[0], b[1], mm_s(v, params)).hold(100 * MS)
                sc.add(Track(fid, t, p, amp))
                fid += 1
                t += p.dur + 300 * MS
    return sc


def s06(params):
    sc = Scenario("S06", "corner crossings", "H7 in the full simulator (replaces the offline model A.3)")
    dx, dy = 1.5 * PITCH_X, 1.5 * PITCH_Y
    t = SETTLE_NS
    fid = 1
    for amp in range(50, 161, 10):
        for v in (30, 100, 200):
            for sign in (1, -1):
                a = (T4[0] - sign * dx, T4[1] - dy)
                b = (T4[0] + sign * dx, T4[1] + dy)
                p = Path(*a).hold(100 * MS).line(b[0], b[1], mm_s(v, params)).hold(100 * MS)
                sc.add(Track(fid, t, p, amp))
                fid += 1
                t += p.dur + 300 * MS
    sc.notes.append("each stroke passes the four-node corner (240, 221.5) and the corners 1.5 cells either side")
    return sc


def s07(params):
    sc = Scenario("S07", "last column", "cb_edge, column-7 snaps (held out)")
    t = SETTLE_NS
    sc.add(Track(1, t, Path(450.0, ROW5).hold(4 * S), 120))
    t += 4 * S + 500 * MS
    for i, x in enumerate((430.0, 450.0, 470.0)):
        p = Path(x, 40.0).line(x, 440.0, mm_s(100, params))
        sc.add(Track(2 + i, t, p, 120))
        t += p.dur + 300 * MS
    sc.image_variants = [{"cfg": {"0x01": 127}}]
    sc.notes.append("run on the image under test and on the variant with cfg[0x01] = 127")
    return sc


def s08(params):
    sc = Scenario("S08", "two fingers", "slot assignment, valley cut, per-row corrections, stale point until death (H6)")
    t = SETTLE_NS
    sc.add(Track(1, t, Path(120.0, ROW5).hold(5 * S), 140))
    sc.add(Track(2, t, Path(390.0, 300.0).circle(330.0, 300.0, 60.0, int(1.5 * S), 3), 140))
    t += 5 * S + 500 * MS
    sc.add(Track(3, t, Path(150.0, 240.0).line(210.0, 240.0, 200.0).line(150.0, 240.0, 200.0), 140))
    sc.add(Track(4, t, Path(330.0, 240.0).line(270.0, 240.0, 200.0).line(330.0, 240.0, 200.0), 140))
    t += 1 * S
    sc.add(Track(5, t, Path(150.0, ROW5).hold(3 * S), 140))
    sc.add(Track(6, t, Path(330.0, ROW5).hold(1500 * MS), 140))
    t += 3 * S + 500 * MS
    sc.add(Track(7, t, Path(195.0, ROW5).hold(3 * S), 140))
    sc.add(Track(8, t, Path(285.0, ROW5).hold(3 * S), 140))
    t += 3 * S + 500 * MS
    sc.add(Track(9, t, Path(150.0, ROW5).hold(3 * S), 140))
    sc.add(Track(10, t, Path(330.0, ROW5).hold(3 * S), 140))
    t += 3 * S + 500 * MS
    sc.add(Track(11, t, Path(node_x(3), 110.0).hold(3 * S), 140))
    sc.add(Track(12, t, Path(node_x(3), 370.0).hold(3 * S), 140))
    sc.notes.append("blocks: still and moving; pinch; one lifts at 1.5 s; 90 units apart; one row; one column")
    return sc


def s09(params):
    sc = Scenario("S09", "palm and wide finger", "palm_holdoff, large-object rejection (quiet_frames = 199)")
    t = SETTLE_NS
    sc.add(Track(1, t, Path(240.0, 240.0).hold(1 * S), 60, 30, 30, sigma=110.0))
    t += 1500 * MS
    sc.add(Track(2, t, Path(300.0, 260.0).hold(1 * S), 60, 30, 30, sigma=110.0))
    sc.add(Track(3, t, Path(100.0, 100.0).hold(1 * S), 140))
    t += 1500 * MS
    for i, sg in enumerate((45.0, 55.0, 65.0)):
        sc.add(Track(4 + i, t, Path(*T1).hold(2 * S), 90, sigma=sg))
        t += 2500 * MS
    return sc


def s10(params):
    sc = Scenario("S10", "noise bursts", "noise_mask, 6 passes, detect_thr rise")
    t = SETTLE_NS
    sc.add(Track(1, t, Path(*T1).hold(5 * S), 140))
    sc.add(Track(2, t + 5500 * MS, Path(60.0, ROW5).line(420.0, ROW5, mm_s(50, params)), 120))
    start = t
    span = 10 * S

    def fn(tn, start=start, span=span):
        out = {"m_listen": 8.0 * min(1.0, max(0.0, (tn - start) / span))}
        for k in range(3):
            b0 = start + (2 + 3 * k) * S
            if b0 <= tn < b0 + 200 * MS:
                out["sigma_w_add"] = 4.0
                out["sigma_row_add"] = 2.0
        return out

    sc.noise_fns.append(fn)
    sc.duration_ns = max(sc.duration_ns, start + span + TAIL_NS)
    sc.notes.append("m_listen set absolutely, ramping from 0 to 8 counts over 10 s (independent of the prior, which is "
                    "0 until W6); three white and row bursts of 200 ms")
    return sc


def s11(params):
    sc = Scenario("S11", "drift", "baseline_drift, after-lift image, both row_spread branches")
    sc.drift = (0.02, 0.5)
    sc.add(Track(1, SETTLE_NS + 60 * S, Path(*T1).hold(10 * S), 140))
    sc.duration_ns = SETTLE_NS + 75 * S
    sc.image_variants = [{"row_spread": "le25"}, {"row_spread": "gt25"}]
    return sc


def s12(params):
    sc = Scenario("S12", "lifts", "lift latency, last move to release, release velocity, step errors, count-0")
    t = SETTLE_NS
    fid = 1
    for i in range(40):
        off = 2 + 28 * uniform(12, "rest-off", i)
        jit = int(12 * MS * uniform(12, "rest-ph", i))
        sc.add(Track(fid, t + jit, Path(*T1).hold(1 * S), 140, 10, off))
        fid += 1
        t += 1 * S + 600 * MS
    for v in (50, 100, 200, 400):
        for i in range(20):
            off = 2 + 28 * uniform(12, "mv-off", v, i)
            jit = int(12 * MS * uniform(12, "mv-ph", v, i))
            p = Path(60.0, ROW5).line(420.0, ROW5, mm_s(v, params))
            sc.add(Track(fid, t + jit, p, 120, 10, off))
            fid += 1
            t += p.dur + 600 * MS
    for i in range(10):
        off = 100 + 200 * uniform(12, "slow-off", i)
        sc.add(Track(fid, t, Path(*T1).hold(1 * S), 140, 10, off))
        fid += 1
        t += 1 * S + 600 * MS
    for i in range(10):
        p = Path(T4[0] - 60.0, T4[1] - 36.9).line(T4[0], T4[1], mm_s(100, params))
        sc.add(Track(fid, t, p, 120, 10, 5))
        fid += 1
        t += p.dur + 600 * MS
    sc.notes.append("lift phase drawn uniformly over 0-12 ms; off ramps 2-30 ms, ten slow 100-300 ms, ten lifts at a corner")
    return sc


def gap_ks(variant):
    return tuple(k for k in GAP_KS if variant != "b" or k >= 3)


def s13(params, variant, reps=20):
    sc = Scenario(f"S13.{variant}", f"gap injection, variant {variant}",
                  "visibility function V(k), physics-free, frame-keyed")
    noise_off = {"sigma_w": 0.0, "sigma_row": 0.0, "sigma_fc": 0.0, "m_listen": 0.0, "m_scan": 0.0}
    sc.noise_fns.append(lambda t: dict(noise_off))
    ks = gap_ks(variant)
    slot = GAP_SLOT_PALM if variant == "d" else GAP_SLOT
    slots = len(ks) * reps
    frames = GAP_FIRST_FRAME + slots * slot + GAP_TAIL_FRAMES
    dur = int(frames * GAP_FRAME_BOUND_MS * MS)
    if variant in GAP_RESTING:
        path = Path(*T1).hold(dur)
    else:
        path = Path(60.0, ROW5)
        while path.dur < dur:
            path.line(420.0, ROW5, mm_s(50, params)).line(60.0, ROW5, mm_s(50, params))
    sc.add(Track(1, SETTLE_NS, path, 150, 10, 0))
    i = 0
    for k in ks:
        for rep in range(reps):
            sc.add_gap(Gap(1, GAP_FIRST_FRAME + i * slot, k, variant))
            i += 1
    sc.notes.append(f"noise off; finger from {SETTLE_NS // MS} ms (calibration and reference frames finger-free); gaps keyed "
                    f"on frame_seq from frame {GAP_FIRST_FRAME}, slot {GAP_SLOT} frames (odd, so the scan parity alternates)")
    if variant == "a":
        sc.notes.append("variant a: resting finger at T1, so the equal pair stays on the same two nodes (5, 4) and (6, 3), "
                        "both in rows the finger forced, at 80 counts (above 74 and 60, untouched by both row corrections)")
    if variant == "d":
        sc.notes.append(f"variant d: slot {GAP_SLOT_PALM} frames, so the 60-frame palm hold-off ends before the next gap")
        sc.notes.append(f"variant d: resting finger at T1; the middle frame of the gap shows a flat palm (disc of radius "
                        f"{GAP_D_RHO:.0f} units at {GAP_D_AMP:.0f} counts): enough nodes for the large-object rule even in a "
                        f"half-row parity frame, and more than 30 nodes above 30, so the palm hold-off starts")
    if variant == "c":
        sc.notes.append("variant c: resting finger (still on its touch-down point); in the gap frames it appears 350 units "
                        "(L1) away, beyond the 2 x cfg[0x1c] = 300 limit of trk_rule, so the live slot is not matched")
    if variant == "b":
        sc.notes.append("variant b starts at k = 3: the hit sits in frame first + k // 2, so k = 1 and 2 have no missed "
                        "frame on one side")
        sc.notes.append("variant b: resting finger at T1, so the hit gives a candidate in either scan parity (row 5, or "
                        "rows 4 and 6 only); on the moving finger a rows-4-and-6 hit 3 units from a column boundary "
                        "stayed at 34 counts, below the 37 of detect_thr, and that gap was no variant-b gap")
    sc.notes.append(f"the finger stays until {GAP_FRAME_BOUND_MS} ms per frame (vendor image 15.6 ms, S 12.9 ms); the runner "
                    f"stops after the last gap plus {GAP_TAIL_FRAMES} frames and checks the finger before and after every gap")
    return sc


def s14(params):
    sc = Scenario("S14", "reset with finger down", "negative image, recalibration paths of 0x068a")
    sc.add(Track(1, 0, Path(*T1).hold(SETTLE_NS + 3 * S), 140, 0, 10))
    sc.duration_ns = SETTLE_NS + 8 * S
    return sc


def s15(params):
    sc = Scenario("S15", "slow touch-down and lift", "threshold flicker, young tracks")
    t = SETTLE_NS
    for i in range(10):
        ramp_ms = 100 + 200 * i / 9
        x, y = (T1, T4)[i % 2]
        sc.add(Track(i + 1, t, Path(x, y).hold(int((2 * ramp_ms + 500) * MS)), 140, ramp_ms, ramp_ms))
        t += int((2 * ramp_ms + 1000) * MS)
    return sc


def s16(params):
    sc = Scenario("S16", "dump-mode twin", "simulator twin of the recordings (time dilation, dump content)")
    t = SETTLE_NS
    for i, (x, y) in enumerate((T1, T2, T3, T4)):
        for amp in (80, 160):
            sc.add(Track(2 * i + amp // 160 + 1, t, Path(x, y).hold(3 * S), amp))
            t += 3 * S + 500 * MS
    sc.host = "record15"
    return sc


def s17(params):
    sc = Scenario("S17", "replay", "real footprints and noise")
    sc.requires = "a recording (replay.py), not generated here"
    return sc


CATALOGUE = {
    "S00": lambda p: s00(p),
    "S00.m3": lambda p: s00(p, True),
    "S01.single": s01_single,
    "S01.double": lambda p: s01_double(p),
    "S01.apart100": lambda p: s01_double(p, 100.0, range(20, 125, 10), 5, "S01.apart100"),
    "S01.apart150": lambda p: s01_double(p, 150.0, range(20, 125, 10), 5, "S01.apart150"),
    "S01.fast": s01_fast,
    "S02": s02,
    "S03": lambda p: s03(p),
    "S04": lambda p: s03(p, 0.7, 14, "S04", "fast circles"),
    "S05": s05,
    "S06": s06,
    "S07": s07,
    "S08": s08,
    "S09": s09,
    "S10": s10,
    "S11": s11,
    "S12": s12,
    "S13.0": lambda p: s13(p, "0"),
    "S13.a": lambda p: s13(p, "a"),
    "S13.b": lambda p: s13(p, "b"),
    "S13.c": lambda p: s13(p, "c"),
    "S13.d": lambda p: s13(p, "d"),
    "S14": s14,
    "S15": s15,
    "S16": s16,
    "S17": s17,
}


def build(sid, params=None):
    return CATALOGUE[sid](params or load_params())


def truth_lines(sc, step_ms=5):
    t = 0
    step = int(step_ms * MS)
    while t <= sc.duration_ns:
        fingers, _ = sc.fingers_at(t, None)
        yield json.dumps({"t_ms": round(t / MS, 3),
                          "fingers": [{"id": f["id"], "x": round(f["x"], 3), "y": round(f["y"], 3),
                                       "amp": round(f["amp"], 3)} for f in fingers]}, sort_keys=True)
        t += step


def main(argv=None):
    ap = argparse.ArgumentParser(prog="scenarios.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list")
    d = sub.add_parser("describe")
    d.add_argument("sid")
    t = sub.add_parser("truth")
    t.add_argument("sid")
    t.add_argument("--step-ms", type=float, default=5.0)
    f = sub.add_parser("selftest")
    f.add_argument("--fault", action="store_true")
    args = ap.parse_args(argv)
    if args.cmd == "list":
        for sid in CATALOGUE:
            sc = build(sid)
            print(f"{sid:13} {sc.duration_ns / S:8.1f} s  {sc.title}")
        return 0
    if args.cmd == "describe":
        print(json.dumps(build(args.sid).describe(), indent=1))
        return 0
    if args.cmd == "truth":
        sc = build(args.sid)
        if sc.requires:
            print(f"{args.sid} needs {sc.requires}", file=sys.stderr)
            return 2
        for line in truth_lines(sc, args.step_ms):
            print(line)
        return 0
    import unittest
    here = os.path.dirname(os.path.abspath(__file__))
    if args.fault:
        import scenarios as target
        target.GAP_SLOT = 52
    suite = unittest.defaultTestLoader.discover(os.path.join(here, "tests"), pattern="test_scenarios.py",
                                                top_level_dir=os.path.join(here, "tests"))
    return 0 if unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())

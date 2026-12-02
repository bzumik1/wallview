#!/usr/bin/env python3
import argparse
import hashlib
import json
import math
import os
import struct
import sys

ROWS, COLS = 13, 8
PITCH_X = 60.0
PITCH_Y = 480.0 / 13
LINE_REG = 0x4000108C
GAIN_REG = 0x4000106E
KINDS = ("row", "listen", "single", "other")
HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_PARAMS = os.path.join(HERE, "params-default.json")


def node_x(c):
    return (c + 0.5) * PITCH_X


def node_y(r):
    return (r + 0.5) * PITCH_Y


def load_params(path=None):
    with open(path or DEFAULT_PARAMS) as f:
        return json.load(f)


def _digest(seed, keys):
    h = hashlib.blake2b(digest_size=16)
    h.update(repr((seed,) + tuple(keys)).encode())
    return h.digest()


def uniform(seed, *keys):
    a, = struct.unpack("<Q", _digest(seed, keys)[:8])
    return (a + 0.5) / 18446744073709551616.0


def gauss(seed, *keys):
    d = _digest(seed, keys)
    a, b = struct.unpack("<QQ", d)
    u1 = (a + 0.5) / 18446744073709551616.0
    u2 = (b + 0.5) / 18446744073709551616.0
    return math.sqrt(-2.0 * math.log(u1)) * math.cos(2.0 * math.pi * u2)


def bit(seed, *keys):
    return _digest(seed, keys)[0] & 1


def comp_code(value):
    return (value >> 2) & 0x3F if (value & 0xF00) == 0xF00 else 0


class Footprint:
    def __init__(self, sub=8):
        self.sub = sub
        self.cache = {}

    def gaussian(self, dx, dy, sigma):
        return math.exp(-(dx * dx + dy * dy) / (2.0 * sigma * sigma))

    def disc_fraction(self, dx, dy, rho):
        n = self.sub
        inside = 0
        r2 = rho * rho
        for i in range(n):
            px = dx + ((i + 0.5) / n - 0.5) * PITCH_X
            for j in range(n):
                py = dy + ((j + 0.5) / n - 0.5) * PITCH_Y
                if px * px + py * py <= r2:
                    inside += 1
        return inside / (n * n)

    def disc(self, dx, dy, rho):
        peak = self.cache.get(rho)
        if peak is None:
            peak = self.disc_fraction(0.0, 0.0, rho) or 1.0
            self.cache[rho] = peak
        return self.disc_fraction(dx, dy, rho) / peak

    def weight(self, finger, r, c):
        dx = node_x(c) - finger["x"]
        dy = node_y(r) - finger["y"]
        if finger.get("shape", "gaussian") == "disc":
            return self.disc(dx, dy, finger["rho"])
        return self.gaussian(dx, dy, finger["sigma"])


class Tremor:
    def __init__(self, seed, fid):
        self.terms = []
        for k in range(3):
            f = 1.0 + 7.0 * uniform(seed, "trem-f", fid, k)
            px = 2 * math.pi * uniform(seed, "trem-px", fid, k)
            py = 2 * math.pi * uniform(seed, "trem-py", fid, k)
            self.terms.append((f, px, py))
        self.norm = math.sqrt(2.0 / len(self.terms))

    def offset(self, t_ns, sigma):
        if sigma <= 0:
            return 0.0, 0.0
        t = t_ns / 1e9
        x = sum(math.sin(2 * math.pi * f * t + px) for f, px, _ in self.terms)
        y = sum(math.sin(2 * math.pi * f * t + py) for f, _, py in self.terms)
        return sigma * self.norm * x, sigma * self.norm * y


class PanelModel:
    def __init__(self, scenario, channels=None, params=None, seed=0):
        if channels is not None and len(channels) != COLS:
            raise ValueError("channels must list the 8 result registers in column order")
        self.scenario = scenario
        self.channels = list(channels) if channels is not None else None
        self.p = params if params is not None else load_params()
        self.seed = seed
        self.fp = Footprint()
        self.tremors = {}
        tr = self.p["transfer"]
        self.k0 = [[tr["k0"] + tr["k0_row_gradient"] * r / (ROWS - 1)
                    + tr["k0_node_spread"] * (uniform(seed, "k0", r, c) - 0.5)
                    for c in range(COLS)] for r in range(ROWS)]
        self.truth_log = []
        self.logged_frames = set()
        self.capped = 0

    def solve_k0(self, line_cal, comp_map, baseline):
        a, b = self.p["transfer"]["a"], self.p["transfer"]["b"]
        for r in range(ROWS):
            for c in range(COLS):
                self.k0[r][c] = baseline[r][c] + a * line_cal[r] - b * (comp_map[r][c] & 0x3F)

    def raw0(self, r, c, line, comp):
        tr = self.p["transfer"]
        return self.k0[r][c] - tr["a"] * line + tr["b"] * comp

    def gain_scale(self, line):
        tr = self.p["transfer"]
        return line / tr["line_ref"] if tr.get("gain_variant") and tr["line_ref"] else 1.0

    def _noise_cfg(self, t_ns):
        n = dict(self.p["noise"])
        n.setdefault("m_ambient", 0.0)
        hook = getattr(self.scenario, "noise_at", None)
        if hook:
            for k, v in hook(t_ns).items():
                if k.endswith("_scale"):
                    n[k[:-6]] = n[k[:-6]] * v
                elif k.endswith("_add"):
                    n[k[:-4]] = n[k[:-4]] + v
                else:
                    n[k] = v
        return n

    def _fingers(self, t_ns, frame_seq):
        fingers, pattern = self.scenario.fingers_at(t_ns, frame_seq)
        sig_trem = self._noise_cfg(t_ns).get("sigma_trem_units", 0.0)
        out = []
        for f in fingers:
            g = dict(f)
            g.setdefault("sigma", self.p["finger"]["sigma_units"])
            g.setdefault("rho", self.p["finger"]["disc_rho_units"])
            tr = self.tremors.get(g["id"])
            if tr is None:
                tr = self.tremors[g["id"]] = Tremor(self.seed, g["id"])
            ox, oy = tr.offset(t_ns, sig_trem)
            g["x"] += ox
            g["y"] += oy
            out.append(g)
        if frame_seq is not None and frame_seq not in self.logged_frames and len(self.truth_log) < 2_000_000:
            self.logged_frames.add(frame_seq)
            self.truth_log.append({"frame_seq": frame_seq, "t_ns": t_ns,
                                   "fingers": [{k: g[k] for k in ("id", "x", "y", "amp", "sigma")} for g in out],
                                   "pattern": bool(pattern)})
        return out, pattern

    def mains(self, t_ns, n):
        t = t_ns / 1e9
        phi = 2 * math.pi * uniform(self.seed, "mains-phase") + 2 * math.pi * n["phase_drift_hz"] * t
        w = 2 * math.pi * n["mains_hz"] * t
        return math.sin(w + phi) + n["h3"] * math.sin(3 * (w + phi))

    def mains_window(self, t0_ns, t1_ns, n):
        if t1_ns <= t0_ns:
            return self.mains(t0_ns, n)
        steps = 4
        return sum(self.mains(t0_ns + (t1_ns - t0_ns) * (k + 0.5) / steps, n) for k in range(steps)) / steps

    def touch_row(self, r, fingers, pattern):
        s = [0.0] * COLS
        frac = [0.0] * COLS
        for f in fingers:
            if f["amp"] <= 0:
                continue
            for c in range(COLS):
                w = self.fp.weight(f, r, c)
                s[c] += f["amp"] * w
                frac[c] = max(frac[c], w)
        if pattern:
            for (pr, pc), v in pattern.items():
                if pr == r:
                    s[pc] += v
        return s, frac

    def column_coupling(self, fingers):
        w = [0.0] * COLS
        for f in fingers:
            if f["amp"] <= 0:
                continue
            for c in range(COLS):
                dx = node_x(c) - f["x"]
                w[c] += (f["amp"] / 150.0) * math.exp(-dx * dx / (2.0 * f["sigma"] * f["sigma"]))
        return w

    def drift(self, r, c, t_ns):
        hook = getattr(self.scenario, "drift_rate", None)
        if not hook:
            return 0.0
        rate = hook(r, c, self.seed)
        return rate * t_ns / 1e9 if rate else 0.0

    def channel_regs(self, afe):
        regs = afe.get("channels", self.channels)
        if regs is None or len(regs) != COLS:
            raise ValueError("no channel register list: pass channels or afe['channels']")
        return list(regs)

    def convert(self, t0_ns, t1_ns, kind, tx_rows, afe, frame_seq):
        tau = (t0_ns + t1_ns) // 2
        n = self._noise_cfg(tau)
        fingers, pattern = self._fingers(tau, frame_seq)
        if kind == "row" and len(tx_rows) == 1:
            return self._row(t0_ns, t1_ns, tx_rows[0], afe, fingers, pattern, n)
        if kind == "listen" or (kind == "other" and not tx_rows):
            return self._listen(t0_ns, t1_ns, afe, fingers, n)
        rows = list(tx_rows) or [0]
        line = afe.get(LINE_REG, 0)
        chans = self.channel_regs(afe)
        out = []
        for c in range(COLS):
            comp = comp_code(afe.get(chans[c], 0))
            v = sum(self.raw0(r, c, line, comp) for r in rows) / len(rows)
            out.append(self._register(v, t0_ns, "base", c))
        return out

    def _register(self, raw, t0_ns, *keys):
        ri = int(round(raw))
        return max(0, min(0xFFFF, 2 * ri + bit(self.seed, "lsb", t0_ns, *keys)))

    def _row(self, t0_ns, t1_ns, r, afe, fingers, pattern, n):
        line = afe.get(LINE_REG, 0)
        g = self.gain_scale(line)
        s, frac = self.touch_row(r, fingers, pattern)
        margin = self.p["finger"]["cap_margin"]
        chans = self.channel_regs(afe)
        clamp_ok = any(f.get("clamp_ok") for f in fingers)
        m = self.mains_window(t0_ns, t1_ns, n) if (n["m_scan"] or n["m_ambient"]) else 0.0
        row_off = n["sigma_row"] * gauss(self.seed, "row", t0_ns, r) if n["sigma_row"] else 0.0
        row_off += n["m_ambient"] * m
        out = []
        for c in range(COLS):
            comp = comp_code(afe.get(chans[c], 0))
            base = self.raw0(r, c, line, comp)
            d = s[c] * g
            if not clamp_ok and d > 0 and d > base - margin:
                d = max(0.0, base - margin)
                self.capped += 1
            noise = row_off
            if n["sigma_w"]:
                noise += n["sigma_w"] * gauss(self.seed, "w", t0_ns, r, c)
            if n["sigma_fc"] and frac[c] > 0:
                noise += n["sigma_fc"] * frac[c] * gauss(self.seed, "fc", t0_ns, r, c)
            if m and n["m_scan"]:
                noise += n["m_scan"] * frac[c] * m
            raw = base - d + noise * g + self.drift(r, c, t0_ns)
            out.append(self._register(raw, t0_ns, r, c))
        return out

    def _listen(self, t0_ns, t1_ns, afe, fingers, n):
        lp = self.p["listen"]
        gain = (afe.get(GAIN_REG, 0) >> 8) & 0xFF
        scale = gain / lp["gain_ref"] if lp["e_scales_with_gain"] else 1.0
        w = self.column_coupling(fingers)
        m = self.mains_window(t0_ns, t1_ns, n) if (n["m_listen"] or n["m_ambient"]) else 0.0
        out = []
        for c in range(COLS):
            e = lp["sigma"] * gauss(self.seed, "listen", t0_ns, c) + (n["m_listen"] * w[c] + n["m_ambient"]) * m
            out.append(self._register(lp["lambda"] * gain + scale * e, t0_ns, "listen", c))
        return out

    def truth(self, t_ns):
        fingers, pattern = self.scenario.fingers_at(t_ns, None)
        return [{k: f.get(k) for k in ("id", "x", "y", "amp", "sigma")} for f in fingers]


def main(argv=None):
    ap = argparse.ArgumentParser(prog="stimulus.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("selftest")
    t.add_argument("--fault", action="store_true")
    s = sub.add_parser("params")
    s.add_argument("--file", default=None)
    args = ap.parse_args(argv)
    if args.cmd == "params":
        print(json.dumps(load_params(args.file), indent=1))
        return 0
    import unittest
    if args.fault:
        sys.path.insert(0, HERE)
        import stimulus as target
        target.comp_code = lambda v: (v >> 2) & 0x1F if (v & 0xF00) == 0xF00 else 0
    suite = unittest.defaultTestLoader.discover(os.path.join(HERE, "tests"), pattern="test_stimulus.py",
                                                top_level_dir=os.path.join(HERE, "tests"))
    return 0 if unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())

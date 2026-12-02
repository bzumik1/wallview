import copy
import math
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import stimulus as st

CHANNELS = [0x5000 + 4 * c for c in range(8)]
LINE = 62


class Stub:
    def __init__(self, fingers=(), pattern=None, noise=None, drift=None, move=None):
        self.fingers = [dict(f) for f in fingers]
        self.pattern = pattern
        self.noise = noise or {}
        self.rate = drift
        self.move = move

    def fingers_at(self, t_ns, frame_seq):
        out = [dict(f) for f in self.fingers]
        if self.move:
            for f in out:
                f["x"] += self.move * t_ns / 1e9
        return out, self.pattern

    def noise_at(self, t_ns):
        return dict(self.noise)

    def drift_rate(self, r, c, seed):
        return self.rate or 0.0


def quiet(params):
    p = copy.deepcopy(params)
    p["noise"].update({"sigma_w": 0.0, "sigma_row": 0.0, "sigma_fc": 0.0, "m_listen": 0.0, "m_scan": 0.0})
    p["listen"]["sigma"] = 0.0
    return p


def afe(line=LINE, comp=30, gain=None):
    a = {st.LINE_REG: line}
    for reg in CHANNELS:
        a[reg] = (comp << 2) | 0xF00
    if gain is not None:
        a[st.GAIN_REG] = (gain << 8) | 0x0A
    return a


def firmware_raw(regs):
    return [min(r >> 1, 255) for r in regs]


class Stimulus(unittest.TestCase):
    def setUp(self):
        self.params = st.load_params()

    def model(self, fingers=(), pattern=None, params=None, seed=3):
        return st.PanelModel(Stub(fingers, pattern), CHANNELS, params or quiet(self.params), seed)

    def test_contract_rejects_wrong_channel_count(self):
        with self.assertRaises(ValueError):
            st.PanelModel(Stub(), CHANNELS[:7], self.params, 1)
        m = st.PanelModel(Stub(), None, quiet(self.params), 1)
        with self.assertRaises(ValueError):
            m.convert(0, 771000, "row", [5], afe(), 1)
        a = afe()
        a["channels"] = tuple(CHANNELS)
        self.assertEqual(m.convert(0, 771000, "row", [5], a, 1), self.model(seed=1).convert(0, 771000, "row", [5], afe(), 1))

    def test_pure_function_of_arguments(self):
        f = [{"id": 1, "x": 210.0, "y": 203.0, "amp": 120.0}]
        m1 = self.model(f, params=self.params)
        m2 = self.model(f, params=self.params)
        calls = [(1000 * k, 1000 * k + 771000, "row", [k % 13], afe(), 10 + k // 13) for k in range(40)]
        a = [m1.convert(*c) for c in calls]
        b = [m2.convert(*c) for c in reversed(calls)][::-1]
        self.assertEqual(a, b)
        self.assertNotEqual(self.model(f, params=self.params, seed=4).convert(*calls[5]), a[5])

    def test_transfer_directions(self):
        m = self.model()
        self.assertLess(m.raw0(5, 3, 70, 30), m.raw0(5, 3, 60, 30))
        self.assertGreater(m.raw0(5, 3, 62, 40), m.raw0(5, 3, 62, 30))

    def test_comp_code_decoding(self):
        self.assertEqual(st.comp_code((37 << 2) | 0xF00), 37)
        self.assertEqual(st.comp_code(0xF00), 0)
        self.assertEqual(st.comp_code(0), 0)

    def test_inverse_reproduces_the_difference(self):
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 120.0}]
        bare = self.model()
        touched = self.model(f)
        for r in range(13):
            a = firmware_raw(bare.convert(0, 771000, "row", [r], afe(), 50))
            b = firmware_raw(touched.convert(0, 771000, "row", [r], afe(), 50))
            for c in range(8):
                w = math.exp(-((st.node_x(c) - f[0]["x"]) ** 2 + (st.node_y(r) - f[0]["y"]) ** 2) / (2 * 31.0 ** 2))
                self.assertLessEqual(abs((a[c] - b[c]) - 120.0 * w), 1.0)

    def test_amplitude_cap_and_clamp_case(self):
        big = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 400.0}]
        m = self.model(big)
        regs = m.convert(0, 771000, "row", [5], afe(), 1)
        self.assertEqual(regs[3] >> 1, 10)
        big[0]["clamp_ok"] = True
        regs = self.model(big).convert(0, 771000, "row", [5], afe(), 1)
        self.assertEqual(regs[3], 0 + (regs[3] & 1))

    def test_no_floor_without_signal(self):
        m = self.model()
        regs = m.convert(0, 771000, "row", [5], afe(line=128), 1)
        self.assertTrue(all(r >> 1 == 0 for r in regs))
        self.assertEqual(m.capped, 0)
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 400.0}]
        m = self.model(f)
        m.convert(0, 771000, "row", [5], afe(), 1)
        self.assertGreater(m.capped, 0)

    def test_ambient_mains_is_common(self):
        p = quiet(self.params)
        p["noise"]["m_ambient"] = 5.0
        m = self.model(params=p)
        for t in range(0, 20_000_000, 2_500_000):
            regs = firmware_raw(m.convert(t, t + 771000, "row", [5], afe(), 1))
            base = firmware_raw(self.model().convert(t, t + 771000, "row", [5], afe(), 1))
            diffs = {a - b for a, b in zip(regs, base)}
            self.assertLessEqual(max(diffs) - min(diffs), 1)

    def test_negative_image_saturates(self):
        m = self.model(pattern={(5, 3): -200.0})
        regs = m.convert(0, 771000, "row", [5], afe(), 1)
        self.assertGreaterEqual(regs[3] >> 1, 255)
        self.assertEqual(firmware_raw(regs)[3], 255)

    def test_footprint_symmetric_centroid(self):
        fp = st.Footprint()
        f = {"x": st.node_x(3), "y": st.node_y(5), "sigma": 31.0, "shape": "gaussian"}
        sx = sum((c - 3) * fp.weight(f, 5, c) for c in range(8))
        sy = sum((r - 5) * fp.weight(f, r, 3) for r in range(13))
        self.assertAlmostEqual(sx, 0.0, places=9)
        self.assertAlmostEqual(sy, 0.0, places=9)
        prev = None
        for x in range(120, 300, 5):
            g = dict(f, x=float(x))
            w = [fp.weight(g, 5, c) for c in range(8)]
            cen = sum(c * v for c, v in enumerate(w)) / sum(w)
            if prev is not None:
                self.assertGreater(cen, prev)
            prev = cen

    def test_disc_flat_top(self):
        fp = st.Footprint()
        f = {"x": st.node_x(3), "y": st.node_y(5), "rho": 80.0, "shape": "disc"}
        self.assertAlmostEqual(fp.weight(f, 5, 3), 1.0, places=9)
        g = dict(f, x=f["x"] + 5.0)
        self.assertAlmostEqual(fp.weight(g, 5, 3), 1.0, places=9)
        far = dict(f, x=f["x"] + 200.0)
        self.assertEqual(fp.weight(far, 5, 3), 0.0)

    def test_listen_grows_with_gain(self):
        m = self.model()
        lo = m.convert(0, 50000, "listen", [], afe(gain=4), 1)
        hi = m.convert(0, 50000, "listen", [], afe(gain=8), 1)
        self.assertTrue(all(b > a for a, b in zip(lo, hi)))
        self.assertEqual(firmware_raw(hi)[0], 8)

    def test_listen_mains_peak_to_peak_follows_phase(self):
        p = quiet(self.params)
        p["noise"]["m_listen"] = 100.0
        p["noise"]["h3"] = 0.0
        p["noise"]["phase_drift_hz"] = 0.0
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 150.0}]
        m = self.model(f, params=p)
        period = 20_000_000
        best = []
        for start in range(0, period, period // 40):
            vals = [m.convert(start + k * 60000, start + k * 60000 + 50000, "listen", [], afe(gain=7), 1)[3] >> 1
                    for k in range(8)]
            best.append(max(vals) - min(vals))
        self.assertGreater(max(best), 3 * max(1, min(best)))

    def test_mains_scan_only_with_m_scan(self):
        p = quiet(self.params)
        p["noise"]["m_listen"] = 10.0
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 120.0}]
        m = self.model(f, params=p)
        vals = {m.convert(t, t + 771000, "row", [5], afe(), 1)[3] >> 1 for t in range(0, 20_000_000, 1_000_000)}
        self.assertEqual(len(vals), 1)

    def test_white_noise_level(self):
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_w": 2.0, "sigma_row": 0.0})
        m = self.model(params=p)
        vals = [m.convert(t * 1000, t * 1000 + 771000, "row", [5], afe(), 1)[2] >> 1 for t in range(2000)]
        mu = sum(vals) / len(vals)
        sd = math.sqrt(sum((v - mu) ** 2 for v in vals) / len(vals))
        self.assertTrue(1.8 < sd < 2.3, sd)

    def test_row_offset_is_common_to_the_row(self):
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_w": 0.0, "sigma_row": 3.0})
        m = self.model(params=p)
        q = self.model()
        for t in range(0, 200000, 1000):
            a = firmware_raw(m.convert(t, t + 771000, "row", [4], afe(), 1))
            b = firmware_raw(q.convert(t, t + 771000, "row", [4], afe(), 1))
            diffs = {a[c] - b[c] for c in range(8)}
            self.assertLessEqual(max(diffs) - min(diffs), 1)

    def test_frame_keyed_gap(self):
        sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
        import scenarios
        sc = scenarios.build("S13.0")
        m = st.PanelModel(sc, CHANNELS, quiet(self.params), 1)
        gap = sc.gap_list[0]
        t = 1_000_000_000
        inside = firmware_raw(m.convert(t, t + 771000, "row", [5], afe(), gap.first))
        outside = firmware_raw(m.convert(t, t + 771000, "row", [5], afe(), gap.first - 1))
        bare = firmware_raw(self.model(seed=1).convert(t, t + 771000, "row", [5], afe(), 1))
        self.assertEqual(inside, bare)
        self.assertGreater(max(b - o for b, o in zip(bare, outside)), 60)

    def test_baseline_kinds(self):
        m = self.model()
        a = m.convert(0, 771000, "single", [], afe(), 1)
        b = m.convert(0, 771000, "other", [2, 3], afe(), 1)
        self.assertEqual(len(a), 8)
        self.assertEqual(len(b), 8)

    def test_solve_k0_from_codes(self):
        m = self.model()
        line = [60 + r for r in range(13)]
        comp = [[20 + c for c in range(8)] for _ in range(13)]
        base = [[190.0 + r - c for c in range(8)] for r in range(13)]
        m.solve_k0(line, comp, base)
        self.assertAlmostEqual(m.raw0(4, 2, line[4], comp[4][2]), base[4][2])


def sd(vals):
    mu = sum(vals) / len(vals)
    return math.sqrt(sum((v - mu) ** 2 for v in vals) / len(vals))


GOLDEN_CONVERT = "c64965e8e6d21147"


class StimulusProperties(unittest.TestCase):
    def setUp(self):
        self.params = st.load_params()

    def model(self, fingers=(), params=None, seed=3, **kw):
        return st.PanelModel(Stub(fingers, **kw), CHANNELS, params or quiet(self.params), seed)

    def raw(self, m, t, r, a=None):
        return firmware_raw(m.convert(t, t + 771000, "row", [r], a or afe(), 1))

    def test_node_geometry(self):
        self.assertEqual(st.node_x(0), 30.0)
        self.assertEqual(st.node_x(7), 450.0)
        self.assertAlmostEqual(st.node_y(0), 480.0 / 26)
        self.assertAlmostEqual(st.node_y(12), 480.0 - 480.0 / 26)

    def test_hash_distributions(self):
        u = [st.uniform(1, "u", k) for k in range(20000)]
        self.assertTrue(all(0.0 < v < 1.0 for v in u))
        self.assertAlmostEqual(sum(u) / len(u), 0.5, delta=0.01)
        g = [st.gauss(1, "g", k) for k in range(20000)]
        self.assertAlmostEqual(sum(g) / len(g), 0.0, delta=0.03)
        self.assertAlmostEqual(sd(g), 1.0, delta=0.03)
        self.assertGreater(max(g), 3.0)
        self.assertLess(min(g), -3.0)
        bits = [st.bit(1, "b", k) for k in range(4000)]
        self.assertAlmostEqual(sum(bits) / len(bits), 0.5, delta=0.04)

    def test_white_noise_independent_between_rows_and_columns(self):
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_w": 2.0, "sigma_row": 0.0})
        m = self.model(params=p)
        a, b, c = [], [], []
        for k in range(1500):
            t = k * 1000
            r4 = self.raw(m, t, 4)
            r5 = self.raw(m, t, 5)
            a.append(r4[2])
            b.append(r5[2])
            c.append(r4[3])
        mu = lambda v: sum(v) / len(v)
        cov = lambda x, y: sum((p - mu(x)) * (q - mu(y)) for p, q in zip(x, y)) / len(x)
        self.assertLess(abs(cov(a, b)) / (sd(a) * sd(b)), 0.1)
        self.assertLess(abs(cov(a, c)) / (sd(a) * sd(c)), 0.1)

    def test_row_offset_varies_over_time(self):
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_w": 0.0, "sigma_row": 3.0})
        m = self.model(params=p)
        q = self.model()
        vals = [self.raw(m, t * 1000, 4)[0] - self.raw(q, t * 1000, 4)[0] for t in range(1500)]
        self.assertTrue(2.6 < sd(vals) < 3.4, sd(vals))

    def test_mid_time_of_a_moving_finger(self):
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 120.0}]
        m = self.model(f, move=10_000.0)
        t0, t1 = 0, 6_000_000
        regs = firmware_raw(m.convert(t0, t1, "row", [5], afe(), 1))
        ref = self.model([dict(f[0], x=f[0]["x"] + 30.0)])
        self.assertEqual(regs, self.raw(ref, t0, 5))

    def test_finger_coupled_noise_only_under_the_finger(self):
        p = quiet(self.params)
        p["noise"]["sigma_fc"] = 3.0
        f = [{"id": 1, "x": st.node_x(1), "y": st.node_y(5), "amp": 120.0}]
        m = self.model(f, params=p)
        near = [self.raw(m, t * 1000, 5)[1] for t in range(800)]
        far = [self.raw(m, t * 1000, 5)[7] for t in range(800)]
        self.assertTrue(2.5 < sd(near) < 3.5, sd(near))
        self.assertEqual(sd(far), 0.0)

    def test_scale_add_and_set_hooks(self):
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_w": 1.0, "sigma_row": 0.0})
        for noise, want in (({"sigma_w_scale": 3.0}, 3.0), ({"sigma_w_add": 1.0}, 2.0), ({"sigma_w": 0.5}, 0.5)):
            m = self.model(params=p, noise=noise)
            vals = [self.raw(m, t * 1000, 6)[4] for t in range(1500)]
            self.assertTrue(0.85 * want < sd(vals) < 1.15 * want + 0.1, (noise, sd(vals)))

    def test_tremor_moves_the_finger_on_both_axes(self):
        p = quiet(self.params)
        p["noise"]["sigma_trem_units"] = 6.0
        m = self.model([{"id": 1, "x": 200.0, "y": 200.0, "amp": 120.0}], params=p)
        xs, ys = [], []
        for k in range(400):
            fingers, _ = m._fingers(k * 5_000_000, None)
            xs.append(fingers[0]["x"])
            ys.append(fingers[0]["y"])
        self.assertTrue(4.5 < sd(xs) < 7.5, sd(xs))
        self.assertTrue(4.5 < sd(ys) < 7.5, sd(ys))
        m2 = self.model([{"id": 1, "x": 200.0, "y": 200.0, "amp": 120.0}], noise={"sigma_trem_units": 6.0})
        self.assertGreater(sd([m2._fingers(k * 5_000_000, None)[0][0]["x"] for k in range(200)]), 4.0)

    def test_drift_is_linear_in_time(self):
        m = self.model(drift=2.0)
        q = self.model()
        d0 = self.raw(m, 0, 3)[2] - self.raw(q, 0, 3)[2]
        d10 = self.raw(m, 10 * 10 ** 9, 3)[2] - self.raw(q, 10 * 10 ** 9, 3)[2]
        self.assertEqual(d0, 0)
        self.assertEqual(d10, 20)

    def test_listen_noise_scales_with_gain_only_when_set(self):
        p = copy.deepcopy(self.params)
        p["listen"]["sigma"] = 2.0
        for scales, ratio in ((True, 2.0), (False, 1.0)):
            p["listen"]["e_scales_with_gain"] = scales
            m = st.PanelModel(Stub(), CHANNELS, p, 3)
            lo = [m.convert(t * 1000, t * 1000 + 50000, "listen", [], afe(gain=7), 1)[2] >> 1 for t in range(1500)]
            hi = [m.convert(t * 1000, t * 1000 + 50000, "listen", [], afe(gain=14), 1)[2] >> 1 for t in range(1500)]
            self.assertAlmostEqual(sd(hi) / sd(lo), ratio, delta=0.2)

    def test_gain_variant_scales_signal_with_line(self):
        p = quiet(self.params)
        p["transfer"]["gain_variant"] = True
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 60.0}]
        bare, touched = self.model(params=p), self.model(f, params=p)
        unclamped = lambda m, line: m.convert(0, 771000, "row", [5], afe(line=line), 1)[3] >> 1
        d62 = unclamped(bare, 62) - unclamped(touched, 62)
        d31 = unclamped(bare, 31) - unclamped(touched, 31)
        self.assertEqual(d62, 60)
        self.assertEqual(d31, 30)

    def test_mains_waveform(self):
        n = dict(self.params["noise"], h3=0.3, phase_drift_hz=0.0, mains_hz=50.0)
        m = self.model()
        phi = 2 * math.pi * st.uniform(3, "mains-phase")
        for t in (0, 1_234_567, 7_000_000, 13_000_000):
            w = 2 * math.pi * 50.0 * t / 1e9 + phi
            self.assertAlmostEqual(m.mains(t, n), math.sin(w) + 0.3 * math.sin(3 * w), places=9)
        self.assertAlmostEqual(m.mains(0, n), m.mains(20_000_000, n), places=9)

    def test_small_amplitude_still_counts(self):
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 1.0}]
        self.assertEqual(self.raw(self.model(), 0, 5)[3] - self.raw(self.model(f), 0, 5)[3], 1)
        f[0]["amp"] = 0.0
        self.assertEqual(self.raw(self.model(), 0, 5), self.raw(self.model(f), 0, 5))

    def test_register_ceiling(self):
        m = self.model(pattern={(5, 3): -40000.0})
        regs = m.convert(0, 771000, "row", [5], afe(), 1)
        self.assertEqual(regs[3], 0xFFFF)

    def test_cap_below_margin_and_count(self):
        f = [{"id": 1, "x": st.node_x(3), "y": st.node_y(5), "amp": 400.0}]
        p = quiet(self.params)
        p["transfer"].update({"k0": 640.4, "k0_node_spread": 0.0, "k0_row_gradient": 0.0})
        m = self.model(f, params=p)
        line = next(v for v in range(60, 120) if 0 < m.raw0(5, 3, v, 30) < 10)
        base = m.raw0(5, 3, line, 30)
        self.assertEqual(self.raw(m, 0, 5, afe(line=line))[3], int(round(base)))
        m2 = self.model([dict(f[0], x=st.node_x(3), amp=400.0)])
        m2.convert(0, 771000, "row", [5], afe(), 1)
        w = [math.exp(-((st.node_x(c) - st.node_x(3)) ** 2) / (2 * 31.0 ** 2)) for c in range(8)]
        expect = sum(1 for c in range(8) if 400 * w[c] > m2.raw0(5, c, 62, 30) - 10)
        self.assertEqual(m2.capped, expect)

    def test_scan_mains_only_under_the_finger(self):
        p = quiet(self.params)
        p["noise"]["m_scan"] = 6.0
        f = [{"id": 1, "x": st.node_x(1), "y": st.node_y(5), "amp": 120.0}]
        m = self.model(f, params=p)
        near = [self.raw(m, t * 1_000_000, 5)[1] for t in range(40)]
        far = [self.raw(m, t * 1_000_000, 5)[7] for t in range(40)]
        self.assertGreater(max(near) - min(near), 6)
        self.assertEqual(max(far) - min(far), 0)

    def test_truth_log_one_entry_per_frame(self):
        m = self.model([{"id": 1, "x": 200.0, "y": 200.0, "amp": 100.0}])
        for f in (5, 5, 6, 6, 6, 7):
            m.convert(f * 10_000_000, f * 10_000_000 + 771000, "row", [2], afe(), f)
        self.assertEqual([e["frame_seq"] for e in m.truth_log], [5, 6, 7])
        self.assertEqual(m.truth_log[0]["fingers"][0]["amp"], 100.0)

    def test_disc_fraction_values(self):
        fp = st.Footprint()
        self.assertEqual(fp.disc_fraction(0.0, 0.0, 1000.0), 1.0)
        self.assertAlmostEqual(fp.disc_fraction(30.0, 0.0, 30.0 + 1e-9), 0.5, delta=0.07)
        self.assertEqual(fp.disc(0.0, 0.0, 0.5), 0.0)
        self.assertEqual(fp.sub, 8)

    def test_solve_k0_masks_flags(self):
        m = self.model()
        comp = [[(20 + c) | 0xC0 for c in range(8)] for _ in range(13)]
        base = [[190.0] * 8 for _ in range(13)]
        m.solve_k0([62] * 13, comp, base)
        self.assertAlmostEqual(m.raw0(4, 2, 62, 22), 190.0)

    def test_golden_convert(self):
        import hashlib
        f = [{"id": 1, "x": 150.0, "y": 210.0, "amp": 110.0}]
        p = copy.deepcopy(self.params)
        p["noise"].update({"sigma_fc": 1.0, "sigma_trem_units": 2.0, "m_listen": 4.0, "m_scan": 1.0, "m_ambient": 0.5})
        m = st.PanelModel(Stub(f, move=40.0), CHANNELS, p, 11)
        h = hashlib.sha256()
        for k in range(200):
            t = k * 777_000
            h.update(bytes(str(m.convert(t, t + 771_000, "row", [k % 13], afe(comp=25 + k % 7), k // 13)), "ascii"))
            h.update(bytes(str(m.convert(t, t + 60_000, "listen", [], afe(gain=k % 9), k // 13)), "ascii"))
        self.assertEqual(h.hexdigest()[:16], GOLDEN_CONVERT)


if __name__ == "__main__":
    unittest.main()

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
    def __init__(self, fingers=(), pattern=None):
        self.fingers = [dict(f) for f in fingers]
        self.pattern = pattern

    def fingers_at(self, t_ns, frame_seq):
        return [dict(f) for f in self.fingers], self.pattern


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


if __name__ == "__main__":
    unittest.main()

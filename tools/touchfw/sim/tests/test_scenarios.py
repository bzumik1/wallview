import math
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import scenarios as scn
import stimulus as st

MS = scn.MS
S = scn.S


def speed_at(track, t, dt=1 * MS):
    x0, y0 = track.path.at(t - track.start)
    x1, y1 = track.path.at(t + dt - track.start)
    return math.hypot(x1 - x0, y1 - y0) / (dt / S)


class Catalogue(unittest.TestCase):
    def setUp(self):
        self.params = st.load_params()

    def test_every_entry_builds_inside_the_panel(self):
        for sid in scn.CATALOGUE:
            sc = scn.build(sid, self.params)
            self.assertGreater(sc.duration_ns, 0, sid)
            self.assertTrue(sc.seeds, sid)
            self.assertTrue(sc.exposes, sid)
            if sc.requires:
                continue
            self.assertEqual(bool(sc.tracks), not sid.startswith("S00"), sid)
            step = max(1, sc.duration_ns // 4000)
            for t in range(0, sc.duration_ns, step):
                fingers, _ = sc.fingers_at(t, None)
                for f in fingers:
                    self.assertTrue(0 <= f["x"] <= 480 and 0 <= f["y"] <= 480, (sid, t, f))
                    self.assertTrue(0 <= f["amp"] <= 255, (sid, t, f))

    def test_truth_is_deterministic(self):
        for sid in ("S03", "S12", "S01.double", "S13.b"):
            a = list(scn.truth_lines(scn.build(sid, self.params), 20))
            b = list(scn.truth_lines(scn.build(sid, self.params), 20))
            self.assertEqual(a, b, sid)

    def test_circle_speeds(self):
        for sid, period in (("S03", 2.0), ("S04", 0.7)):
            tr = scn.build(sid, self.params).tracks[0]
            v = speed_at(tr, tr.start + int(0.3 * S))
            self.assertAlmostEqual(v, 2 * math.pi * 100.0 / period, delta=0.01 * v)

    def test_stroke_speeds(self):
        sc = scn.build("S05", self.params)
        want = [v / self.params["mm_per_unit"] for v in (50, 150, 400)]
        got = [speed_at(tr, tr.start + 100 * MS + tr.path.segs[1][2] // 2) for tr in sc.tracks]
        for v in got:
            self.assertTrue(any(abs(v - w) <= 0.005 * w for w in want), v)
        for w in want:
            self.assertEqual(sum(1 for v in got if abs(v - w) <= 0.005 * w), 8)

    def test_per_lap_amplitude_in_range(self):
        tr = scn.build("S03", self.params).tracks[0]
        amps = {round(tr.state(tr.start + k * 50 * MS)["amp"]) for k in range(40, 380)}
        self.assertTrue(all(80 <= a <= 150 for a in amps))
        self.assertGreater(len(amps), 3)

    def test_gap_schedule(self):
        for v in "0abcd":
            sc = scn.build("S13." + v, self.params)
            self.assertEqual(len(sc.gap_list), len(scn.GAP_KS) * 20)
            seen = set()
            for g in sc.gap_list:
                fr = set(g.frames())
                self.assertFalse(fr & seen)
                seen |= fr
            starts = sorted(g.first for g in sc.gap_list)
            self.assertEqual({b - a for a, b in zip(starts, starts[1:])}, {scn.GAP_SLOT})
            self.assertEqual(scn.GAP_SLOT % 2, 1)

    def test_gap_variants(self):
        t = 2 * S
        g = scn.build("S13.0", self.params).gap_list[30]
        sc = scn.build("S13.0", self.params)
        self.assertEqual(sc.fingers_at(t, g.first), ([], None))
        self.assertEqual(len(sc.fingers_at(t, g.first - 1)[0]), 1)
        sc = scn.build("S13.a", self.params)
        g = sc.gap_list[30]
        fingers, pat = sc.fingers_at(t, g.first)
        self.assertEqual(fingers, [])
        (a, va), (b, vb) = sorted(pat.items())
        self.assertEqual(va, vb)
        self.assertEqual((b[0] - a[0], b[1] - a[1]), (1, -1))
        sc = scn.build("S13.b", self.params)
        g = sc.gap_list[200]
        hits = [f for f in g.frames() if sc.fingers_at(t, f)[0]]
        self.assertEqual(hits, [g.first + g.k // 2])
        sc = scn.build("S13.c", self.params)
        g = sc.gap_list[30]
        moved = sc.fingers_at(t, g.first)[0][0]
        base = sc.fingers_at(t, g.first - 1)[0][0]
        self.assertGreaterEqual(abs(moved["x"] - base["x"]), 150)
        sc = scn.build("S13.d", self.params)
        g = sc.gap_list[200]
        mid = sc.fingers_at(t, g.first + g.k // 2)[0][0]
        self.assertGreater(mid["sigma"], 100)

    def test_double_tap_off_times(self):
        sc = scn.build("S01.double", self.params)
        offs = set()
        for a, b in zip(sc.tracks[0::2], sc.tracks[1::2]):
            offs.add(round((b.start - a.end) / MS))
        self.assertEqual(offs, set(range(20, 125, 5)))
        phases = {sc.tracks[k].start % (12 * MS) for k in range(0, 40, 2)}
        self.assertGreater(len(phases), 10)

    def test_clamp_case_is_labelled(self):
        sc = scn.build("S02", self.params)
        flagged = [tr for tr in sc.tracks if tr.clamp_ok]
        self.assertEqual(len(flagged), 1)
        self.assertGreater(flagged[0].amp, 190)


if __name__ == "__main__":
    unittest.main()

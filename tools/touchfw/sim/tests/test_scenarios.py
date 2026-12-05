import json
import math
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import scenarios as scn
import stimulus as st

MS = scn.MS
S = scn.S
GOLDEN_TRUTH = "b5dfeea9d19483fe"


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

    def test_no_finger_before_settling_except_s14(self):
        for sid in scn.CATALOGUE:
            sc = scn.build(sid, self.params)
            early = any(sc.fingers_at(t, None)[0] for t in range(0, scn.SETTLE_NS, 10 * MS))
            self.assertEqual(early, sid == "S14", sid)
        sc = scn.build("S13.0", self.params)
        self.assertEqual(sc.fingers_at(0, 0), ([], None))

    def test_amplitude_below_cap_unless_labelled(self):
        for sid in scn.CATALOGUE:
            sc = scn.build(sid, self.params)
            for tr in sc.tracks:
                if tr.clamp_ok:
                    continue
                times = [tr.start + (tr.end - tr.start) * k // 50 for k in range(51)]
                top = max((tr.state(t)["amp"] for t in times if tr.state(t)), default=0)
                self.assertLessEqual(top, 185, (sid, tr.fid))

    def test_noise_scenarios_are_absolute(self):
        n = scn.build("S00.m3", self.params).noise_at(0)
        self.assertEqual(n["m_ambient"], 3.0)
        sc = scn.build("S10", self.params)
        self.assertGreater(sc.noise_at(sc.tracks[0].start + 9 * S)["m_listen"], 6.0)

    def gap_probe(self, sid):
        sc = scn.build(sid, self.params)
        t = scn.SETTLE_NS + 2 * S
        firsts = sorted({g.first for g in sc.gap_list})
        return sc, t, firsts

    def frames_without_finger(self, sc, t, lo, hi):
        return [f for f in range(lo, hi) if not sc.fingers_at(t, f)[0]]

    def test_gap_lengths_counted_through_fingers_at(self):
        for v, ks in (("0", list(range(1, 13))), ("a", list(range(1, 13)))):
            sc, t, firsts = self.gap_probe("S13." + v)
            self.assertEqual(firsts[0], scn.GAP_FIRST_FRAME)
            got = []
            for i, first in enumerate(firsts):
                missing = self.frames_without_finger(sc, t, first - 3, first + 16)
                self.assertTrue(missing, (v, first))
                self.assertEqual(missing[0], first, (v, first))
                self.assertEqual(missing, list(range(first, first + len(missing))), (v, first))
                got.append(len(missing))
            self.assertEqual(sorted(set(got)), ks)
            self.assertEqual([got.count(k) for k in ks], [20] * len(ks))
            self.assertEqual(got[:20], [1] * 20)
            self.assertEqual(got[-20:], [12] * 20)

    def test_gap_slots_alternate_parity(self):
        for v, slot in (("0", 53), ("d", 101)):
            sc, t, firsts = self.gap_probe("S13." + v)
            self.assertEqual({b - a for a, b in zip(firsts, firsts[1:])}, {slot})
            self.assertEqual(len({f % 2 for f in firsts}), 2)
        self.assertGreater(scn.GAP_SLOT_PALM, 60 + max(scn.GAP_KS) + 20)

    def test_variant_b_one_hit_in_the_middle(self):
        sc, t, firsts = self.gap_probe("S13.b")
        ks = []
        for first in firsts:
            seen = [bool(sc.fingers_at(t, f)[0]) for f in range(first, first + 16)]
            end = next(i for i in range(len(seen) - 1, -1, -1) if not seen[i]) + 1
            k = end
            hits = [i for i in range(k) if seen[i]]
            self.assertEqual(hits, [k // 2], first)
            ks.append(k)
        self.assertEqual(min(ks), 3)
        self.assertEqual(max(ks), 12)

    def test_variant_a_crosses_60_without_a_finger(self):
        sc, t, firsts = self.gap_probe("S13.a")
        for first in firsts[::37]:
            fingers, pat = sc.fingers_at(t, first)
            self.assertEqual(fingers, [])
            (n1, v1), (n2, v2) = sorted(pat.items())
            self.assertEqual(v1, v2)
            self.assertGreater(v1, 60.0)
            self.assertGreaterEqual(v1, 2 * 37)
            self.assertEqual((n2[0] - n1[0], n2[1] - n1[1]), (1, -1))

    def test_resting_variants_keep_their_nodes(self):
        self.assertEqual(scn.GAP_RESTING, ("a", "b", "c", "d"))
        for v in "abcd":
            sc, t, firsts = self.gap_probe("S13." + v)
            pos = {tuple(round(q) for q in (f["x"], f["y"])) for first in firsts[::40]
                   for f in sc.fingers_at(t + first * 7 * MS, first - 1)[0]}
            self.assertEqual(pos, {(210, 203)}, v)
        sc, t, firsts = self.gap_probe("S13.a")
        pats = {tuple(sorted(sc.fingers_at(t, f)[1])) for f in firsts[::30]}
        self.assertEqual(pats, {((5, 4), (6, 3))})

    def test_variant_c_beyond_the_rule_distance(self):
        sc, t, firsts = self.gap_probe("S13.c")
        for first in firsts[::23]:
            moved = sc.fingers_at(t, first)[0][0]
            base = sc.fingers_at(t, first - 1)[0][0]
            l1 = abs(moved["x"] - base["x"]) + abs(moved["y"] - base["y"])
            self.assertGreaterEqual(l1, 300)
            self.assertTrue(0 <= moved["x"] <= 480 and 0 <= moved["y"] <= 480)
            self.assertEqual(moved["amp"], base["amp"])

    def test_variant_d_reaches_the_large_object_count(self):
        sc, t, firsts = self.gap_probe("S13.d")
        first = firsts[200]
        k = next(g.k for g in sc.gap_list if g.first == first)
        mid = sc.fingers_at(t, first + k // 2)[0]
        self.assertEqual(len(mid), 1)
        f = mid[0]
        fp = st.Footprint()
        vals = [f["amp"] * fp.weight(f, r, c) for r in range(13) for c in range(8)]
        self.assertGreaterEqual(sum(1 for v in vals[::2] if v >= 74), 28)
        self.assertGreater(sum(1 for v in vals if v > 30), 30)
        others = [x for x in range(first, first + k) if x != first + k // 2]
        self.assertTrue(all(not sc.fingers_at(t, x)[0] for x in others))

    def test_finger_covers_every_gap_at_the_slowest_frame(self):
        for v in "0abcd":
            sc = scn.build("S13." + v, self.params)
            tr = sc.tracks[0]
            last = max(g.first + g.k for g in sc.gap_list) + scn.GAP_TAIL_FRAMES
            self.assertGreaterEqual(tr.end, int(last * 16 * MS) + scn.SETTLE_NS)
            self.assertEqual(tr.amp, 150)

    def test_ramps(self):
        tr = scn.build("S12", self.params).tracks[0]
        self.assertAlmostEqual(tr.state(tr.start + tr.on // 2)["amp"], 70.0, delta=1.0)
        self.assertIsNone(tr.state(tr.start - 1))
        self.assertAlmostEqual(tr.state(tr.end - tr.off // 2)["amp"], 70.0, delta=1.0)
        self.assertIsNone(tr.state(tr.end + 1))
        self.assertEqual(tr.state(tr.start + 200 * MS)["amp"], 140)

    def test_circle_turns_counter_clockwise_in_report_units(self):
        tr = scn.build("S03", self.params).tracks[0]
        (x0, y0), (x1, y1) = tr.path.at(0), tr.path.at(50 * MS)
        a0 = math.atan2(y0 - 240, x0 - 240)
        a1 = math.atan2(y1 - 240, x1 - 240)
        self.assertGreater((a1 - a0) % (2 * math.pi), 0)
        self.assertLess((a1 - a0) % (2 * math.pi), math.pi)

    def test_golden_truth(self):
        import hashlib
        h = hashlib.sha256()
        for sid in scn.CATALOGUE:
            sc = scn.build(sid, self.params)
            h.update(json.dumps(sc.describe(), sort_keys=True).encode())
            if sc.requires:
                continue
            step = max(5.0, sc.duration_ns / scn.MS / 3000)
            for line in scn.truth_lines(sc, step):
                h.update(line.encode())
            for t in range(0, sc.duration_ns, sc.duration_ns // 50):
                h.update(json.dumps(sc.noise_at(t), sort_keys=True).encode())
            h.update(repr([round(sc.drift_rate(r, c, 1), 9) for r in range(13) for c in range(8)]).encode())
        self.assertEqual(h.hexdigest()[:16], GOLDEN_TRUTH)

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

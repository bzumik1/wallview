import os
import random
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import replay as rp
import stimulus as st

MS = 1_000_000


def mode1_payload(hist, thr=37, rng=None):
    rng = rng or random.Random(1)
    b = bytearray(270)
    b[0:104] = bytes(hist)
    b[211] = thr
    b[212:254] = bytes(rng.randrange(256) for _ in range(42))
    b[254:262] = bytes(range(1, 9))
    b[262:270] = bytes(range(10, 18))
    return bytes(b)


def mode5_payload(diff, thr=37):
    b = bytearray(270)
    for i, v in enumerate(diff):
        u = v & 0xFFFF
        b[i] = u & 0xFF
        b[104 + i] = u >> 8
    b[211] = thr
    b[254:262] = bytes(8)
    b[262:270] = bytes([8] * 8)
    return bytes(b)


def mode4_payload(comp, line):
    b = bytearray(152)
    b[0:104] = bytes(comp)
    b[104:107] = bytes((0xB4, 0x00, 0x40))
    b[107:115] = bytes(range(8))
    b[123:136] = bytes(line)
    return bytes(b)


def shifted(payload):
    return payload[1:] + b"\x5a"


def recording(dumps, extra=()):
    lines = ["T 1000 1700000000000000000 start record 15 60 100 early", "Z 2000 reset"]
    t = 100 * MS
    counter = 3
    for mode, payload in dumps:
        lines.append(f"R {t}")
        lines.append(f"P {mode} {t + 10000} {t + 300000} {t + 25 * MS} {t + 26 * MS} {len(payload)} {payload.hex()}")
        lines.append(f"F {t + 26 * MS}")
        lines.append(f"C {t + 27 * MS} {t + 27 * MS + 900000} {counter + 1} ok 0 {counter + 1}")
        t += 60 * MS
        counter += 3
    lines.extend(extra)
    lines.append(f"T {t} 1700000000100000000 end count {len(dumps)} touch=0 shift1=0 frame4=no")
    return lines


def write(lines):
    f = tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False)
    f.write("\n".join(lines) + "\n")
    f.close()
    return f.name


class Replay(unittest.TestCase):
    def parse(self, lines):
        p = write(lines)
        try:
            return rp.parse(p)
        finally:
            os.unlink(p)

    def test_mode1_mode5_mode4_round_trip(self):
        rng = random.Random(5)
        hist = [rng.randrange(170, 210) for _ in range(104)]
        diff = [rng.randrange(-300, 300) for _ in range(104)]
        comp = [rng.randrange(64) | (rng.randrange(4) << 6) for _ in range(104)]
        line = [rng.randrange(40, 90) for _ in range(13)]
        runs = self.parse(recording([(1, mode1_payload(hist, 41)), (5, mode5_payload(diff)), (4, mode4_payload(comp, line))]))
        self.assertEqual(len(runs), 1)
        d1, d5, d4 = runs[0].dumps
        a = rp.decode(d1)
        self.assertEqual([v for row in a["hist1"] for v in row], hist)
        self.assertEqual(a["detect_thr"], 41)
        self.assertEqual(a["listen_noise"], list(range(1, 9)))
        self.assertEqual(a["listen_mean"], list(range(10, 18)))
        b = rp.decode(d5)
        self.assertEqual([v for row in b["diff"] for v in row], diff)
        c = rp.decode(d4)
        self.assertEqual([v for row in c["comp_map"] for v in row], [v & 0x3F for v in comp])
        self.assertEqual([v for row in c["comp_flags"] for v in row], [v >> 6 for v in comp])
        self.assertEqual(c["line_cal"], line)
        self.assertEqual(c["snapshot"][:3], [0xB4, 0x00, 0x40])

    def test_frame_from_following_counter(self):
        runs = self.parse(recording([(1, mode1_payload([180] * 104))] * 3))
        self.assertEqual([d.frame for d in runs[0].dumps], [3, 6, 9])

    def test_one_byte_shift(self):
        hist = list(range(150, 254))
        runs = self.parse(recording([(1, shifted(mode1_payload(hist, 39))), (5, shifted(mode5_payload([-5] * 104)))]))
        d1, d5 = runs[0].dumps
        self.assertTrue(d1.aligned and d1.shifted)
        a = rp.decode(d1)
        flat = [v for row in a["hist1"] for v in row]
        self.assertIsNone(flat[0])
        self.assertEqual(flat[1:], hist[1:])
        self.assertEqual(a["detect_thr"], 39)
        self.assertEqual(rp.decode(d5)["diff"][12][7], -5)
        self.assertIsNone(rp.decode(d5)["diff"][0][0])

    def test_misaligned_dump_is_rejected(self):
        bad = bytes([0xA5] * 270)
        runs = self.parse(recording([(1, bad)]))
        self.assertFalse(runs[0].dumps[0].aligned)
        self.assertIsNone(rp.decode(runs[0].dumps[0]))
        self.assertEqual(rp.summary(runs)[0]["misaligned"], 1)

    def test_reference_and_difference(self):
        rng = random.Random(9)
        base = [rng.randrange(175, 205) for _ in range(104)]
        dumps = []
        for k in range(20):
            dumps.append((1, mode1_payload([v + (k % 3) - 1 for v in base])))
        touched = list(base)
        touched[5 * 8 + 3] -= 120
        dumps.append((1, mode1_payload(touched)))
        runs = self.parse(recording(dumps))
        ref = rp.Reference.from_runs(runs)
        self.assertIn("mean", ref.source)
        d = rp.difference(ref, rp.decode(runs[0].dumps[-1]))
        self.assertAlmostEqual(d[5][3], 120.0, delta=1.0)
        self.assertAlmostEqual(d[0][0], 0.0, delta=1.0)

    def test_frame4_dump_ties_the_reference(self):
        lines = recording([(1, mode1_payload([190] * 104))])
        lines = [l.replace(" 4 ok 0 4", " 5 ok 0 5") if l.startswith("C ") else l for l in lines]
        runs = self.parse(lines)
        self.assertEqual(runs[0].dumps[0].frame, 4)
        ref = rp.Reference.from_runs(runs)
        self.assertEqual(ref.source, "frame 4 dump")

    def test_reports_and_events_kept(self):
        rep = bytes([0x16, 0x0D, 0x0C, 0x23, 30, 1, 0xAB] + [0] * 21)
        runs = self.parse(recording([], extra=[f"D 5000 8600 {rep.hex()}", "A 8700 sent", "W 9000 mode5-37",
                                              "V 9100 1 shift1", "M 9200", "K 9300 d10a sent"]))
        r = runs[0]
        self.assertEqual(r.reports[0][2], rep)
        tags = [e[0] for e in r.events]
        self.assertEqual(tags.count("W"), 1)
        self.assertIn("M", tags)
        self.assertIn("K", tags)

    def test_replay_scenario_feeds_the_panel_model(self):
        base = [190] * 104
        touched = list(base)
        touched[5 * 8 + 3] = 70
        runs = self.parse(recording([(1, mode1_payload(base))] * 10 + [(1, mode1_payload(touched))]))
        ref = rp.Reference.from_runs(runs)
        sc = rp.ReplayScenario(runs, ref)
        last = sc.times[-1]
        fingers, pattern = sc.fingers_at(last + 1, None)
        self.assertEqual(fingers, [])
        self.assertAlmostEqual(pattern[(5, 3)], 120.0, delta=0.5)
        p = st.load_params()
        p["noise"].update({"sigma_w": 0.0, "sigma_row": 0.0})
        m = st.PanelModel(sc, [0x5000 + 4 * c for c in range(8)], p, 1)
        a = {st.LINE_REG: 62}
        a.update({0x5000 + 4 * c: (30 << 2) | 0xF00 for c in range(8)})
        before = m.convert(0, 771000, "row", [5], a, 1)[3] >> 1
        after = m.convert(last + 1, last + 771001, "row", [5], a, 1)[3] >> 1
        self.assertEqual(before - after, 120)


if __name__ == "__main__":
    unittest.main()

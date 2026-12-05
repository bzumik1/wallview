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
        ref = rp.Reference.from_run(runs[0])
        self.assertIn("quiet-dump rule", ref.source)
        d = rp.difference(ref, rp.decode(runs[0].dumps[-1]))
        self.assertAlmostEqual(d[5][3], 120.0, delta=1.0)
        self.assertAlmostEqual(d[0][0], 0.0, delta=1.0)

    def test_frame4_dump_ties_the_reference(self):
        lines = recording([(1, mode1_payload([190] * 104))])
        lines = [l.replace(" 4 ok 0 4", " 5 ok 0 5") if l.startswith("C ") else l for l in lines]
        runs = self.parse(lines)
        self.assertEqual(runs[0].dumps[0].frame, 4)
        ref = rp.Reference.from_run(runs[0])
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
        sc = rp.ReplayScenario(runs)
        last = sc.times[-1]
        fingers, pattern = sc.fingers_at(last + 1, None)
        self.assertEqual(fingers, [])
        self.assertAlmostEqual(pattern[(5, 3)], 120.0, delta=0.5)
        p = st.load_params()
        m = st.PanelModel(sc, [0x5000 + 4 * c for c in range(8)], p, 1)
        a = {st.LINE_REG: 62}
        a.update({0x5000 + 4 * c: (30 << 2) | 0xF00 for c in range(8)})
        before = m.convert(0, 771000, "row", [5], a, 1)[3] >> 1
        after = m.convert(last + 1, last + 771001, "row", [5], a, 1)[3] >> 1
        self.assertEqual(before - after, 120)


class ParserRules(unittest.TestCase):
    def parse(self, lines):
        p = write(lines)
        try:
            return rp.parse(p)
        finally:
            os.unlink(p)

    def test_truncated_payloads_rejected(self):
        good = mode1_payload([190] * 104)
        lines = recording([(1, good[:215]), (4, mode4_payload([30] * 104, [60] * 13)[:120]), (1, good)])
        d = self.parse(lines)[0].dumps
        self.assertFalse(d[0].aligned)
        self.assertIn("needs 270", d[0].problem)
        self.assertFalse(d[1].aligned)
        self.assertTrue(d[2].aligned)
        self.assertIsNone(rp.decode(d[0]))

    def test_length_field_must_match(self):
        good = mode1_payload([190] * 104)
        lines = recording([(1, good)])
        lines = [l.replace(" 270 ", " 266 ") if l.startswith("P ") else l for l in lines]
        d = self.parse(lines)[0].dumps[0]
        self.assertFalse(d.aligned)
        self.assertIn("length field", d.problem)

    def test_uniform_payloads_rejected(self):
        d = self.parse(recording([(1, bytes(270)), (5, bytes([0xA5] * 270))]))[0].dumps
        self.assertEqual([x.aligned for x in d], [False, False])
        self.assertTrue(all("all bytes" in x.problem for x in d))

    def test_one_counter_read_frames_only_the_last_dump(self):
        p = mode1_payload([190] * 104)
        lines = ["T 1 2 start record 1 60 100 early", "Z 3 reset",
                 f"P 1 10 20 30 40 270 {p.hex()}", f"P 1 50 60 70 80 270 {p.hex()}",
                 "C 90 95 12 ok 0 12", f"P 1 100 110 120 130 270 {p.hex()}", "C 140 145 15 BAD 0 15"]
        d = self.parse(lines)[0].dumps
        self.assertEqual([x.frame for x in d], [None, 11, None])

    def test_errors_carry_the_line_number(self):
        with self.assertRaises(ValueError) as cm:
            self.parse(["T 1 2 start record 1 60 100 early", "P 1 10 20 30 40 270 zz"])
        self.assertIn("line 2", str(cm.exception))

    def test_implausible_dumps_stay_out_of_the_reference(self):
        good = [190] * 104
        low = [20] * 104
        dumps = [(1, mode1_payload(good))] * 4 + [(1, mode1_payload(low))] * 3
        ref = rp.Reference.from_run(self.parse(recording(dumps))[0])
        self.assertAlmostEqual(ref.values[0][0], 190.0)
        self.assertIn("of 3 mode-1 dumps", ref.source)

    def test_shift_offsets_exact(self):
        hist = list(range(150, 254))
        d1 = self.parse(recording([(1, shifted(mode1_payload(hist, 39)))]))[0].dumps[0]
        self.assertEqual(rp.decode(d1)["listen_mean"], list(range(10, 18)))
        self.assertEqual(rp.decode(d1)["listen_noise"], list(range(1, 9)))
        comp = list(range(104))
        d4 = self.parse(recording([(4, shifted(mode4_payload([c % 64 for c in comp], list(range(50, 63)))))]))[0].dumps[0]
        self.assertTrue(d4.shifted)
        self.assertEqual(rp.decode(d4)["line_cal"], list(range(50, 63)))
        self.assertEqual(rp.decode(d4)["comp_map"][12][7], 103 % 64)

    def test_mode1_alignment_needs_the_whole_zero_block(self):
        p = bytearray(mode1_payload([190] * 104))
        p[104] = 1
        d = self.parse(recording([(1, bytes(p))]))[0].dumps[0]
        self.assertFalse(d.aligned)

    def test_stats_block_length(self):
        rng = random.Random(3)
        p = mode1_payload([190] * 104, rng=rng)
        d = self.parse(recording([(1, p)]))[0].dumps[0]
        dec = rp.decode(d)
        self.assertEqual(len(dec["stats"]), 42)
        self.assertEqual(dec["stats"], list(p[212:254]))
        self.assertEqual(dec["diag"], [0, 0, 0, 37])

    def test_replay_uses_mode1_only_and_request_time(self):
        base = [190] * 104
        runs = self.parse(recording([(1, mode1_payload(base))] * 5 + [(5, mode5_payload([100] * 104))]))
        sc = rp.ReplayScenario(runs)
        self.assertEqual(len(sc.frames), 5)
        self.assertEqual(sc.times, [d.req_start - runs[0].reset_t for d in runs[0].dumps[:5]])

    def test_reference_skips_early_frames(self):
        dumps = [(1, mode1_payload([150] * 104))] + [(1, mode1_payload([190] * 104))] * 4
        runs = self.parse(recording(dumps))
        self.assertEqual(runs[0].dumps[0].frame, 3)
        ref = rp.Reference.from_run(runs[0])
        self.assertAlmostEqual(ref.values[0][0], 190.0)


class ParserDetails(unittest.TestCase):
    def parse(self, lines):
        p = write(lines)
        try:
            return rp.parse(p)
        finally:
            os.unlink(p)

    def test_schedule_needs_record(self):
        self.assertIsNone(self.parse(["T 1 2 start other 15 60 100 early"])[0].schedule)
        self.assertIsNone(self.parse(["T 1 2 start record"])[0].schedule)
        self.assertEqual(self.parse(["T 1 2 start record 415 60 100 late"])[0].schedule, "415")

    def test_mode4_unshifted_flag(self):
        d = self.parse(recording([(4, mode4_payload([30] * 104, [60] * 13))]))[0].dumps[0]
        self.assertTrue(d.aligned)
        self.assertFalse(d.shifted)
        self.assertEqual(d.data[0], 30)

    def test_mode5_tail_blocks(self):
        p = bytearray(mode5_payload([3] * 104, thr=44))
        p[212:254] = bytes(range(100, 142))
        p[254:262] = bytes(range(20, 28))
        p[262:270] = bytes(range(30, 38))
        dec = rp.decode(self.parse(recording([(5, bytes(p))]))[0].dumps[0])
        self.assertEqual(dec["stats"], list(range(100, 142)))
        self.assertEqual(dec["listen_noise"], list(range(20, 28)))
        self.assertEqual(dec["listen_mean"], list(range(30, 38)))
        self.assertEqual(dec["detect_thr"], 44)

    def test_unknown_long_lines_are_events(self):
        r = self.parse(["T 1 2 start record 1 60 100 early", "U 1 2 3 4 5 6 7 8 9", "W 1 2 3 4", "V 5 6 end 7"])[0]
        self.assertEqual(r.dumps, [])
        self.assertEqual(r.counters, [])
        self.assertIsNone(r.end)
        self.assertEqual([e[0] for e in r.events], ["U", "W", "V"])

    def test_counter_lines(self):
        p = mode1_payload([190] * 104)
        r = self.parse(["T 1 2 start record 1 60 100 early", f"P 1 10 20 30 40 270 {p.hex()}", "C 90 95 12 ok"])[0]
        self.assertEqual(r.counters, [(90, 12, True)])
        self.assertEqual(r.dumps[0].frame, 11)

    def test_reference_limit_is_24_below(self):
        dumps = []
        for k in range(8):
            h = [190] * 104
            if k in (2, 3):
                h[0] = 190 - 24
            if k in (4, 5):
                h[1] = 190 - 23
            dumps.append((1, mode1_payload(h)))
        ref = rp.Reference.from_run(self.parse(recording(dumps))[0])
        self.assertIn("mean of the 5 dumps", ref.source)
        self.assertIn("80th percentile", ref.source)

    def test_reference_includes_frame_5(self):
        lines = recording([(1, mode1_payload([170] * 104))] + [(1, mode1_payload([190] * 104))] * 3)
        lines = [l.replace(" 4 ok 0 4", " 6 ok 0 6") if l.startswith("C ") else l for l in lines]
        r = self.parse(lines)[0]
        self.assertEqual(r.dumps[0].frame, 5)
        ref = rp.Reference.from_run(r)
        self.assertIn("of 4 mode-1 dumps", ref.source)

    def test_reference_with_unknown_node(self):
        dumps = [(1, shifted(mode1_payload([190] * 104)))] * 5
        ref = rp.Reference.from_run(self.parse(recording(dumps))[0])
        self.assertIsNone(ref.values[0][0])
        self.assertAlmostEqual(ref.values[0][1], 190.0)

    def test_summary_counts(self):
        s = rp.summary(self.parse(recording([(1, mode1_payload([190] * 104))] * 3 + [(5, mode5_payload([0] * 104))])))[0]
        self.assertEqual(s["dumps"], {1: 3, 5: 1})
        self.assertEqual(s["detect_thr"], {"37": 4})


class ParserMore(unittest.TestCase):
    def parse(self, lines):
        p = write(lines)
        try:
            return rp.parse(p)
        finally:
            os.unlink(p)

    def test_mode4_blocks(self):
        b = bytearray(mode4_payload(list(range(104)), list(range(60, 73))))
        b[115:123] = bytes(range(200, 208))
        b[136:144] = bytes(range(1, 9))
        b[144:152] = bytes(range(11, 19))
        dec = rp.decode(self.parse(recording([(4, bytes(b))]))[0].dumps[0])
        self.assertEqual(len(dec["snapshot"]), 11)
        self.assertEqual(dec["snapshot"][3:], list(range(8)))
        self.assertEqual(dec["extra"], list(range(200, 208)))
        self.assertEqual(dec["line_cal"], list(range(60, 73)))
        self.assertEqual(dec["listen_noise"], list(range(1, 9)))
        self.assertEqual(dec["listen_mean"], list(range(11, 19)))

    def test_times_of_dumps_and_reports(self):
        rep = bytes([0x16, 0, 0, 0, 30, 1, 0xAB] + [0] * 21)
        r = self.parse(["T 1 2 start record 1 60 100 early", "K 3 d10a sent", "Z 7 reset",
                        f"P 1 10 20 30 40 270 {mode1_payload([190] * 104).hex()}", f"D 50 60 {rep.hex()}"])[0]
        d = r.dumps[0]
        self.assertEqual((d.req_start, d.req_end, d.read_end, d.fall, d.length), (10, 20, 30, 40, 270))
        self.assertEqual(r.reports[0][:2], (50, 60))
        self.assertEqual(r.reset_t, 7)

    def test_quantile_limit_documented(self):
        dumps = []
        for k in range(20):
            h = [190] * 104
            if k < 16:
                h[10] = 90
            dumps.append((1, mode1_payload(h)))
        with self.assertRaises(rp.ReferenceRefused):
            rp.Reference.from_run(self.parse(recording(dumps))[0])
        dumps = [(1, mode1_payload([190 if (k % 20 > 16 or i != 10) else 90 for i in range(104)])) for k in range(20)]
        with self.assertRaises(rp.ReferenceRefused):
            rp.Reference.from_run(self.parse(recording(dumps))[0])

    def test_plausibility_bounds(self):
        self.assertTrue(rp.plausible([[250] * 8] * 13))
        self.assertFalse(rp.plausible([[251] * 8] * 13))
        self.assertTrue(rp.plausible([[100] * 8] * 13))
        self.assertFalse(rp.plausible([[99] * 8] * 13))
        h = [[100] * 8 for _ in range(6)] + [[200] * 8 for _ in range(7)]
        self.assertEqual(sorted(v for row in h for v in row)[52], 200)
        self.assertTrue(rp.plausible(h))
        self.assertFalse(rp.plausible([[None] * 8] * 13))

    def test_frame_at_edges(self):
        runs = self.parse(recording([(1, mode1_payload([190] * 104))] * 5))
        sc = rp.ReplayScenario(runs)
        self.assertIsNone(sc.frame_at(sc.times[0] - 1))
        self.assertIsNotNone(sc.frame_at(sc.times[0]))

    def test_replay_noise_terms_all_zero(self):
        runs = self.parse(recording([(1, mode1_payload([190] * 104))] * 5))
        self.assertEqual(set(rp.ReplayScenario(runs).noise_at(0).values()), {0.0})

    def test_summary_shift_count(self):
        s = rp.summary(self.parse(recording([(1, shifted(mode1_payload([190] * 104)))] * 2)))[0]
        self.assertEqual(s["shift1"], 2)
        self.assertTrue(any("node (0, 0)" in w for w in s["warnings"]))


class ReplayReference(unittest.TestCase):
    def parse(self, lines):
        p = write(lines)
        try:
            return rp.parse(p)
        finally:
            os.unlink(p)

    def test_reference_is_per_run(self):
        a = recording([(1, mode1_payload([190] * 104))])
        a = [l.replace(" 4 ok 0 4", " 5 ok 0 5") if l.startswith("C ") else l for l in a]
        b = recording([(1, mode1_payload([196] * 104))] * 6)
        runs = self.parse(a + b)
        self.assertEqual(len(runs), 2)
        self.assertEqual(rp.Reference.from_run(runs[0]).source, "frame 4 dump")
        r2 = rp.Reference.from_run(runs[1])
        self.assertAlmostEqual(r2.values[3][3], 196.0)
        d = rp.difference(r2, rp.decode(runs[1].dumps[-1]))
        self.assertEqual(d[3][3], 0.0)
        with self.assertRaises(ValueError):
            rp.ReplayScenario(runs)

    def test_finger_down_in_14_of_20_dumps(self):
        rng = random.Random(4)
        dumps = []
        for k in range(20):
            h = [190 + rng.choice((-1, 0, 1)) for _ in range(104)]
            if k % 10 < 7:
                h[5 * 8 + 3] -= 100
            dumps.append((1, mode1_payload(h)))
        runs = self.parse(recording(dumps))
        ref = rp.Reference.from_run(runs[0])
        self.assertAlmostEqual(ref.values[5][3], 190.0, delta=1.0)
        touched = rp.difference(ref, rp.decode(runs[0].dumps[0]))
        idle = rp.difference(ref, rp.decode(runs[0].dumps[7]))
        self.assertAlmostEqual(touched[5][3], 100.0, delta=2.0)
        self.assertAlmostEqual(idle[5][3], 0.0, delta=2.0)

    def test_schedule_and_tool_frame4(self):
        runs = self.parse(recording([(1, mode1_payload([190] * 104))]))
        self.assertEqual(runs[0].schedule, "15")
        self.assertFalse(runs[0].tool_frame4)
        lines = recording([(1, mode1_payload([190] * 104))])
        lines = [l.replace(" 4 ok 0 4", " 5 ok 0 5") if l.startswith("C ") else l for l in lines]
        s = rp.summary(self.parse(lines))[0]
        self.assertTrue(s["frame4"])
        self.assertTrue(any("G-SIM-21" in w for w in s["warnings"]))

    def test_replay_times_from_reset_and_request(self):
        runs = self.parse(recording([(1, mode1_payload([190] * 104))] * 5))
        sc = rp.ReplayScenario(runs)
        self.assertEqual(sc.times[0], runs[0].dumps[0].req_start - runs[0].reset_t)

    def test_replay_adds_no_synthetic_noise(self):
        runs = self.parse(recording([(1, mode1_payload([190] * 104))] * 5))
        sc = rp.ReplayScenario(runs)
        m = st.PanelModel(sc, [0x5000 + 4 * c for c in range(8)], st.load_params(), 1)
        a = {st.LINE_REG: 62}
        a.update({0x5000 + 4 * c: (30 << 2) | 0xF00 for c in range(8)})
        vals = {m.convert(t, t + 771000, "row", [5], a, 1)[3] >> 1 for t in range(0, 50_000_000, 1_000_000)}
        self.assertEqual(len(vals), 1)


if __name__ == "__main__":
    unittest.main()

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import simmetrics as sm

MS = 1_000_000
S_ = 1_000_000_000


def report(points, status, x, y):
    b = bytearray(28)
    b[0] = (1 << 4) | (status << 1)
    b[1] = x >> 4
    b[2] = y >> 4
    b[3] = ((x & 0xF) << 4) | (y & 0xF)
    b[4] = 30
    b[5] = points
    b[6] = 0xAB
    return bytes(b)


def capture(events):
    lines = []
    for kind, t, *rest in events:
        if kind == "P":
            x, y = rest
            lines.append(f"D {t} {t + 3 * MS} 1 3 {x} {y} 171")
        elif kind == "E0":
            x, y = rest
            lines.append(f"D {t} {t + 3 * MS} 1 0 {x} {y} 171")
        elif kind == "C0":
            lines.append(f"D {t} {t + 3 * MS} 0 0 0 0 171")
    return lines


def write(lines):
    f = tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False)
    f.write("\n".join(lines) + "\n")
    f.close()
    return f.name


class Metrics(unittest.TestCase):
    def run_lines(self, lines):
        p = write(lines)
        try:
            return sm.analyse_file(p)
        finally:
            os.unlink(p)

    def test_dropout_and_lift(self):
        ev = []
        t = 0
        for k in range(50):
            ev.append(("P", t, 200 + k, 200))
            t += 12 * MS
        ev.append(("E0", t, 250, 200))
        t += 20 * MS
        ev.append(("C0", t, 0, 0))
        t += 30 * MS
        for k in range(50):
            ev.append(("P", t, 260 + k, 200))
            t += 12 * MS
        t += 2000 * MS
        for k in range(10):
            ev.append(("P", t, 100, 100))
            t += 12 * MS
        r = self.run_lines(capture(ev))
        self.assertEqual(r["dropouts"], 1)
        self.assertEqual(r["dropout_list"][0]["pattern"], "status0+count0")
        self.assertEqual(r["dropout_list"][0]["reads"], 2)
        self.assertEqual(r["lifts"], 1)
        self.assertEqual(r["pressed_reads"], 110)
        self.assertEqual(r["dropouts_one_read"], 0)

    def test_gap_over_limit_is_a_lift(self):
        ev = [("P", 0, 100, 100), ("E0", 10 * MS, 100, 100), ("P", 500 * MS, 100, 100)]
        r = self.run_lines(capture(ev))
        self.assertEqual(r["dropouts"], 0)
        self.assertEqual(r["lifts"], 1)

    def test_silent_gap_stays_in_contact(self):
        ev = [("P", 0, 100, 100), ("P", 1000 * MS, 100, 100)]
        r = self.run_lines(capture(ev))
        self.assertEqual(r["lifts"], 0)
        self.assertEqual(r["dropouts"], 0)

    def test_snap_ratio(self):
        ev = []
        t = 0
        for k in range(30):
            ev.append(("P", t, 300, 300))
            t += 12 * MS
        ev.append(("P", t, 177, 177))
        r = self.run_lines(capture(ev))
        self.assertEqual(r["snaps_ratio"], 1)
        self.assertEqual(r["steps_over_40_without_unpressed"], 1)

    def test_corner_crossing_counted_once(self):
        self.assertEqual(sm.count_crossings([(200, 200), (280, 245)]), 1)
        self.assertEqual(sm.count_crossings([(200, 200), (280, 245), (200, 200)]), 2)
        self.assertEqual(sm.corner_at(240, 221.5), (3, 5))
        self.assertIsNone(sm.corner_at(240, 203))

    def test_rest_jitter_window(self):
        ev = []
        t = 0
        for k in range(400):
            ev.append(("P", t, 300 + (k % 2), 300))
            t += 10 * MS
        r = self.run_lines(capture(ev))
        self.assertIsNotNone(r["jitter_rms"])
        self.assertAlmostEqual(r["jitter_rms"], 0.5, places=2)
        self.assertGreater(r["rest_s"], 3.5)

    def test_record_converter(self):
        lines = [["F", "100"], ["D", "200", "300", report(1, 3, 1234 % 480, 321).hex()], ["A", "301", "sent"],
                 ["C", "400", "410", "77", "ok", "0", "5"], ["C", "500", "510", "78", "BAD", "0", "5"],
                 ["X", "600", "read", "5"], ["R", "700"]]
        out = sm.record_to_touchprobe(lines)
        self.assertEqual(out[0], "F 100")
        f = out[1].split()
        self.assertEqual(f[:8], ["D", "200", "300", "1", "3", str(1234 % 480), "321", "171"])
        self.assertEqual(out[2], "C 400 77 1")
        self.assertEqual(out[3], "C 500 78 0")
        self.assertEqual(out[4], "E 600")
        self.assertEqual(out[5], "R 700")

    def test_count0_report_decodes(self):
        b = bytearray(28)
        b[6] = 0xAB
        self.assertEqual(sm.decode_report(bytes(b))[:2], (0, 0))


def full_report(points):
    b = bytearray(28)
    b[5] = len(points)
    b[6] = 0xAB
    for i, (pid, ev, x, y, amp) in enumerate(points):
        o = 0 if i == 0 else 7 + 5 * (i - 1)
        b[o] = (pid << 4) | (ev << 1)
        b[o + 1] = x >> 4
        b[o + 2] = y >> 4
        b[o + 3] = ((x & 0xF) << 4) | (y & 0xF)
        b[o + 4] = amp & 0xFF
    return bytes(b)


def host_line(t, points):
    raw = full_report(points)
    p0 = points[0] if points else (0, 0, 0, 0, 0)
    ev = p0[1] if points else 0
    return [f"F {t - 1 * MS}", f"D {t} {t + 3 * MS} {len(points)} {ev} {p0[2]} {p0[3]} 171 {raw.hex()}"]


class HostMetrics(unittest.TestCase):
    def setUp(self):
        import scenarios as scn
        self.scn = scn

    def scenario(self, tracks, pairs=()):
        sc = self.scn.Scenario("T", "test", "test")
        for t in tracks:
            sc.add(t)
        sc.pairs = list(pairs)
        return sc

    def run_host(self, lines, sc):
        p = write(lines)
        try:
            return sm.host_metrics(p, sc)
        finally:
            os.unlink(p)

    def test_latency_last_move_and_velocity(self):
        scn = self.scn
        speed = 300.0
        path = scn.Path(100.0, 200.0).line(400.0, 200.0, speed)
        tr = scn.Track(1, 1000 * MS, path, 120, 10, 10)
        sc = self.scenario([tr])
        lines = []
        t = 1030 * MS
        while t < tr.end - 5 * MS:
            x = int(round(100 + speed * (t - tr.start) / 1e9))
            lines += host_line(t, [(1, 3, x, 200, 40)])
            t += 12 * MS
        last_x = int(round(100 + speed * (t - 12 * MS - tr.start) / 1e9))
        lines += host_line(t + 30 * MS, [(1, 3, last_x, 200, 40)])
        lines += host_line(t + 40 * MS, [(1, 0, last_x, 200, 40)])
        lines += host_line(t + 60 * MS, [])
        r = self.run_host(lines, sc)
        self.assertAlmostEqual(r["touch_down_ms"]["p50"], 25.0, delta=0.1)
        self.assertEqual(r["lift_event0_ms"]["n"], 1)
        self.assertAlmostEqual(r["last_move_to_release_ms"]["p50"], 52.0, delta=0.1)
        self.assertEqual(r["last_move_under_80ms_share"], 1.0)
        self.assertLess(r["release_velocity_ratio_100ms"]["p50"], 1.0)
        self.assertGreater(r["release_velocity_ratio_100ms"]["p50"], 0.5)
        self.assertEqual(r["ghost_points"], 0)
        self.assertLess(r["position_error"]["p95"], 3.0)

    def test_double_tap_separation(self):
        scn = self.scn
        tracks, pairs = [], []
        lines = []
        t = 1000 * MS
        fid = 1
        for off in (20, 40, 60, 80):
            for rep in range(4):
                a = scn.Track(fid, t, scn.Path(210.0, 203.0).hold(60 * MS), 140, 8, 8)
                b = scn.Track(fid + 1, t + (60 + off) * MS, scn.Path(210.0, 203.0).hold(60 * MS), 140, 8, 8)
                tracks += [a, b]
                pairs.append((a, b, off))
                lines += host_line(t + 20 * MS, [(1, 3, 210, 203, 40)])
                if off >= 60:
                    lines += host_line(a.end + 15 * MS, [(1, 0, 210, 203, 40)])
                lines += host_line(b.start + 30 * MS, [(2, 3, 210, 203, 40)])
                lines += host_line(b.end + 40 * MS, [(2, 0, 210, 203, 40)])
                fid += 2
                t = b.end + 400 * MS
        r = self.run_host(lines, self.scenario(tracks, pairs))
        self.assertEqual(r["double_tap_share"], {"20": 0.0, "40": 0.0, "60": 1.0, "80": 1.0})
        self.assertEqual(r["double_tap_separation_ms"], 60)

    def test_ghost_and_stale_points(self):
        scn = self.scn
        tr = scn.Track(1, 1000 * MS, scn.Path(210.0, 203.0).hold(500 * MS), 140)
        lines = host_line(1100 * MS, [(1, 3, 210, 203, 40), (2, 3, 450, 400, 30)])
        lines += host_line(1700 * MS, [(1, 3, 210, 203, 40)])
        r = self.run_host(lines, self.scenario([tr]))
        self.assertEqual(r["ghost_points"], 1)
        self.assertEqual(r["stale_points"], 1)

    def test_amplitude_unwrap(self):
        self.assertEqual(sm.unwrap_amplitudes([250, 254, 2, 6, 3]), [250, 254, 258, 262, 259])
        self.assertEqual(sm.unwrap_amplitudes([10, 10, 12], [False, True, False]), [10, None, 12])

    def test_step_rule(self):
        tq = sm.QUIET_FRAME_NS
        self.assertEqual(sm.step_rule(1, 12 * MS), 1)
        self.assertEqual(sm.step_rule(3, 25 * MS), 3)
        self.assertEqual(sm.step_rule(3, int(2 * tq - 8 * MS)), 3)
        self.assertEqual(sm.step_rule(3, int(2 * tq - 8 * MS) - 1), 2)
        self.assertEqual(sm.step_rule(4, int(3 * tq + 30 * MS)), 4)
        self.assertEqual(sm.step_rule(4, int(3 * tq + 30 * MS) + 1), 5)
        self.assertIsNone(sm.step_rule(5, 15 * MS))
        self.assertEqual(sm.step_rule(2, 45 * MS), 3)

    def test_report_points(self):
        pts = sm.report_points(full_report([(1, 3, 100, 200, 30), (2, 3, 300, 400, 20)]))
        self.assertEqual([(p["id"], p["x"], p["y"]) for p in pts], [(1, 100, 200), (2, 300, 400)])


def pressed_run(t0, n, x=200, y=200, step=12 * MS):
    return [("P", t0 + k * step, x, y) for k in range(n)]


class Definitions(unittest.TestCase):
    def run_lines(self, lines):
        p = write(lines)
        try:
            return sm.analyse_file(p)
        finally:
            os.unlink(p)

    def gap_case(self, gap_ms, unpressed):
        ev = pressed_run(0, 20)
        t_last = ev[-1][1]
        if unpressed:
            ev.append(("E0", t_last + 10 * MS, 200, 200))
        ev += pressed_run(t_last + gap_ms * MS, 20)
        return self.run_lines(capture(ev))

    def test_dropout_limit_boundary(self):
        self.assertEqual(self.gap_case(399, True)["dropouts"], 1)
        r = self.gap_case(400, True)
        self.assertEqual((r["dropouts"], r["lifts"]), (0, 1))
        self.assertEqual(self.gap_case(401, True)["lifts"], 1)

    def test_silent_gap_boundary(self):
        r = self.gap_case(1499, False)
        self.assertEqual((r["dropouts"], r["lifts"]), (0, 0))
        r = self.gap_case(1500, False)
        self.assertEqual(r["lifts"], 1)
        self.assertEqual(r["ambiguous_lifts"], [])
        self.assertEqual(self.gap_case(1000, True)["ambiguous_lifts"], [1000.0])

    def test_only_status_3_is_pressed(self):
        lines = [f"D {k * 12 * MS} {k * 12 * MS + MS} 1 {s} 200 200 171" for k, s in enumerate([3, 3, 1, 2, 7, 3, 3])]
        r = self.run_lines(lines)
        self.assertEqual(r["pressed_reads"], 4)
        self.assertEqual(r["dropouts"], 1)
        self.assertEqual(r["dropout_list"][0]["reads"], 3)

    def test_counter_lines(self):
        lines = capture(pressed_run(0, 200, step=10 * MS))
        lines += [f"C {k * 200 * MS} {20 * k} 1" for k in range(10)]
        lines += [f"C {k * 200 * MS + 100 * MS} {999999} 0" for k in range(9)]
        lines += [f"C {5 * S_ + 2 * S_} 500 1".replace("S_", "1000000000")]
        r = self.run_lines(lines)
        self.assertAlmostEqual(r["counter_moving"] or r["counter_rest"], 100.0, delta=0.01)

    def test_short_d_lines_and_hex(self):
        p = write(["D 0 1 1 3 200 200", "D 10 11 1 3 200 200 171 " + report(1, 3, 200, 200).hex(),
                   "D 20 21 1 3 200 200 171 abcd"])
        try:
            reads, _ = sm.load_capture(p)
        finally:
            os.unlink(p)
        self.assertEqual(len(reads), 2)
        self.assertIsNotNone(reads[0].raw)
        self.assertIsNone(reads[1].raw)

    def test_converter_round_trip(self):
        rng = __import__("random").Random(5)
        for status in range(8):
            for n in range(5):
                x, y = rng.randrange(481), rng.randrange(481)
                b = bytearray(report(n, status, x, y))
                b[5] = n | (0x80 if n % 2 else 0)
                out = sm.record_to_touchprobe([["D", "1", "2", bytes(b).hex()]])[0].split()
                self.assertEqual(out[3:8], [str(n), str(status), str(x), str(y), "171"])
        self.assertEqual(sm.record_to_touchprobe([["D", "1", "2", "00" * 6]]), ["E 1"])
        self.assertTrue(sm.record_to_touchprobe([["D", "1", "2", "00" * 7]])[0].startswith("D "))

    def test_corner_and_phase_boundaries(self):
        self.assertEqual(sm.corner_at(240 + 15, sm.GRID_Y * 6 + 9), (3, 5))
        self.assertIsNone(sm.corner_at(240 + 15.01, sm.GRID_Y * 6))
        self.assertIsNone(sm.corner_at(240, sm.GRID_Y * 6 + 9.01))
        self.assertTrue(sm.by_column_line(255.0))
        self.assertFalse(sm.by_column_line(255.01))

    def test_crossings_interpolate_long_jumps(self):
        self.assertEqual(sm.count_crossings([(200.0, 200.0), (280.0, 243.0)]), 1)
        self.assertEqual(sm.count_crossings([(180.0, 160.0), (300.0, 290.0)]), 3)
        self.assertEqual(sm.count_crossings([(240.0, 221.5)]), 0)

    def test_corner_dropout_counts(self):
        ev = pressed_run(0, 30, 238, 222)
        t = ev[-1][1]
        ev += [("E0", t + 10 * MS, 238, 222)] + pressed_run(t + 60 * MS, 30, 242, 222)
        ev += pressed_run(ev[-1][1] + 2000 * MS, 30, 100, 100)
        ev += [("E0", ev[-1][1] + 10 * MS, 100, 100)]
        ev += pressed_run(ev[-1][1] + 60 * MS, 30, 100, 100)
        r = self.run_lines(capture(ev))
        self.assertEqual(r["dropouts"], 2)
        self.assertEqual(r["dropouts_corner"], 1)
        self.assertEqual(r["relanding_jump_p50"], 4.0)
        self.assertEqual(r["dropouts_near_column"], 1)

    def test_rest_time_and_rates(self):
        r = self.run_lines(capture(pressed_run(0, 301, step=10 * MS)))
        self.assertAlmostEqual(r["rest_s"], 3.0, places=2)
        self.assertAlmostEqual(r["rate_rest"], 100.0, places=1)
        self.assertAlmostEqual(r["jitter_rest_s"], 2.7, places=1)

    def test_host_counter_parse_and_interior(self):
        p = write(["C 1 5 1", "C 2 6 0", "F 3", "D 4 5 1 3 200 200 171"])
        try:
            reads, falls, counts = sm.load_host(p)
        finally:
            os.unlink(p)
        self.assertEqual(counts, [(1, 5, True), (2, 6, False)])
        self.assertEqual(falls, [3])
        self.assertTrue(sm.interior(60.0, sm.GRID_Y))
        self.assertTrue(sm.interior(420.0, 480 - sm.GRID_Y))
        self.assertFalse(sm.interior(59.9, 240.0))
        self.assertFalse(sm.interior(240.0, 480 - sm.GRID_Y + 0.1))

    def test_step_rule_neighbours(self):
        tq = sm.QUIET_FRAME_NS
        self.assertEqual(sm.step_rule(2, 44 * MS), 3)
        self.assertEqual(sm.step_rule(6, 30 * MS), 5)
        self.assertIsNone(sm.step_rule(9, int(3 * tq)))

    def test_step_rule_v7_takes_the_counter_for_long_touched_frames(self):
        tq = sm.QUIET_FRAME_NS
        self.assertEqual(sm.step_rule(1, 35 * MS), 2)
        self.assertEqual(sm.step_rule_v7(1, 35 * MS), 1)
        self.assertEqual(sm.step_rule_v7(3, 55 * MS), 3)
        self.assertEqual(sm.step_rule_v7(1, 50 * MS), 1)
        self.assertIsNone(sm.step_rule_v7(1, 50 * MS + 1))
        self.assertEqual(sm.step_rule_v7(4, int(3 * tq - 8 * MS)), 4)
        self.assertIsNone(sm.step_rule_v7(4, int(3 * tq - 8 * MS) - 1))
        self.assertIsNone(sm.step_rule_v7(0, 5 * MS))

    def test_frame_steps_takes_the_rule(self):
        tq = sm.QUIET_FRAME_NS
        lines = []
        for k, f in enumerate((10, 11, 12)):
            t = int(10 * tq) + k * 35 * MS
            lines += [f"F {t}", f"D {t + 200_000} {t + 3_800_000} 1 3 200 200 171", f"C {t + 4_200_000} {f + 1} 1"]
        p = write(lines)
        try:
            reads, falls, counts = sm.load_host(p)
        finally:
            os.unlink(p)
        self.assertEqual(sm.frame_steps(reads, counts, falls)[0], [None, 2, 2])
        self.assertEqual(sm.frame_steps(reads, counts, falls, rule=sm.step_rule_v7)[0], [None, 1, 1])


def f3_capture(frames):
    tq = sm.QUIET_FRAME_NS
    lines = []
    for f, kind in frames:
        t = int(f * tq)
        lines.append(f"F {t}")
        pts, st = {"P": (1, 3), "E": (1, 0), "C": (0, 0)}[kind]
        lines.append(f"D {t + 200_000} {t + 3_800_000} {pts} {st} 200 200 171")
        lines.append(f"C {t + 4_200_000} {f + 1} 1")
    return lines


class HoldEvents(unittest.TestCase):
    def events(self, frames):
        p = write(f3_capture(frames))
        try:
            reads, falls, counts = sm.load_host(p)
        finally:
            os.unlink(p)
        steps, share = sm.frame_steps(reads, counts, falls)
        self.assertEqual(share, 1.0)
        return reads, steps, sm.hold_events(reads, steps)

    def test_s7_hidden_and_visible(self):
        seq = [(f, "P") for f in range(10, 20)] + [(f, "P") for f in range(24, 40)]
        seq += [(f, "P") for f in range(44, 60)]
        seq += [(64, "P"), (65, "E"), (67, "P")] + [(f, "P") for f in range(68, 80)]
        reads, steps, ev = self.events(seq)
        self.assertEqual(len(ev["hidden_type"]), 2)
        self.assertEqual(len(ev["visible_dropouts"]), 1)
        self.assertEqual(ev["event0_patterns"], [(1, 5)])
        self.assertEqual(sorted(s for _, s in ev["steps_above_3"]), [5, 5, 5])

    def test_s_pattern(self):
        seq = [(f, "P") for f in range(10, 20)] + [(22, "P"), (23, "E"), (25, "P")] + [(f, "P") for f in range(26, 30)]
        reads, steps, ev = self.events(seq)
        self.assertEqual(ev["hidden_type"], [])
        self.assertEqual(ev["steps_above_3"], [])
        self.assertEqual(ev["event0_patterns"], [(1, 3)])
        self.assertEqual(len(ev["visible_dropouts"]), 1)

    def test_lift_is_not_a_dropout(self):
        seq = [(f, "P") for f in range(10, 20)] + [(24, "P"), (25, "E"), (27, "C"), (200, "P"), (201, "P")]
        reads, steps, ev = self.events(seq)
        self.assertEqual(ev["visible_dropouts"], [])

    def test_counter_needed_after_each_read(self):
        lines = [l for l in f3_capture([(f, "P") for f in range(10, 20)]) if not l.startswith("C ")]
        p = write(lines)
        try:
            reads, falls, counts = sm.load_host(p)
        finally:
            os.unlink(p)
        steps, share = sm.frame_steps(reads, counts, falls)
        self.assertEqual(share, 0.0)
        self.assertEqual(set(steps), {None})


class HostEdges(unittest.TestCase):
    def setUp(self):
        import scenarios as scn
        self.scn = scn

    def run_host(self, lines, tracks):
        sc = self.scn.Scenario("T", "test", "test")
        for t in tracks:
            sc.add(t)
        p = write(lines)
        try:
            return sm.host_metrics(p, sc)
        finally:
            os.unlink(p)

    def test_touch_down_window_and_near_limit(self):
        scn = self.scn
        tr = scn.Track(1, 1000 * MS, scn.Path(200.0, 200.0).hold(500 * MS), 140, 10, 10)
        lines = host_line(990 * MS, [(1, 3, 200, 200, 40)])
        lines += host_line(1020 * MS, [(1, 3, 280, 200, 40)])
        r = self.run_host(lines, [tr])
        self.assertAlmostEqual(r["touch_down_ms"]["p50"], 15.0, delta=0.1)
        lines = host_line(1020 * MS, [(1, 3, 281, 200, 40)]) + host_line(1040 * MS, [(1, 3, 200, 200, 40)])
        r = self.run_host(lines, [tr])
        self.assertAlmostEqual(r["touch_down_ms"]["p50"], 35.0, delta=0.1)

    def test_release_velocity_diagonal(self):
        scn = self.scn
        path = scn.Path(100.0, 100.0).line(400.0, 400.0, 300.0)
        tr = scn.Track(1, 1000 * MS, path, 120, 10, 10)
        lines = []
        t = 1030 * MS
        while t < tr.end - 5 * MS:
            x, y = path.at(t - tr.start)
            lines += host_line(t, [(1, 3, int(round(x)), int(round(y)), 40)])
            t += 12 * MS
        lines += host_line(t + 30 * MS, [(1, 0, 400, 400, 40)])
        r = self.run_host(lines, [tr])
        self.assertAlmostEqual(r["release_velocity_ratio_100ms"]["p50"], 1.0, delta=0.12)
        self.assertEqual(r["release_velocity_ratio_50ms"]["n"], 0)


if __name__ == "__main__":
    unittest.main()

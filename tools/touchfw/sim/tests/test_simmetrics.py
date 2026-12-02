import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import simmetrics as sm

MS = 1_000_000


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


if __name__ == "__main__":
    unittest.main()

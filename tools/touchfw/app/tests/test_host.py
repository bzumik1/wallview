import random
import subprocess
import tempfile
import unittest
from pathlib import Path

from support import APP, CLANG, needs_clang

DRIVER = APP / "tests" / "host" / "driver.c"
SANITIZE = ["-fsanitize=undefined,address", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]
INT_MIN = -2 ** 31
INT_MAX = 2 ** 31 - 1
U32 = 2 ** 32 - 1


def s32(value):
    value &= U32
    return value - 2 ** 32 if value >> 31 else value


def s16(value):
    value &= 0xFFFF
    return value - 0x10000 if value >> 15 else value


def ref_div(a, b):
    if b == 0:
        return 0, a
    q = abs(a) // abs(b)
    if (a < 0) != (b < 0):
        q = -q
    return s32(q), s32(a - q * b)


def ref_udiv(a, b):
    if b == 0:
        return 0, a
    return a // b, a % b


def median3(s, a, b):
    return sorted((s, a, b))[1]


def ref_row(mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks):
    samples, ref, h1, h2 = list(samples), list(ref), list(h1), list(h2)
    if marker < row:
        marker = row
    elif marker > row:
        marker = 0xFF
    if fsr == 1:
        for i in range(8):
            h1[i] = h2[i] = ref[i] = samples[i] & 0xFF
    hit = any(s16(ref[i] - samples[i]) >= 2 * mark or s16(ref[i] - samples[i]) <= s16(neg) for i in range(8))
    if hit:
        marks |= 1 << row
        if row > 0:
            marks |= 1 << (row - 1)
        if row < rows - 1:
            marks |= 1 << (row + 1)
    for i in range(8):
        s, a, b = samples[i], h1[i], h2[i]
        if marker == 0xFF and filt == 1:
            h2[i], h1[i], samples[i] = a, s & 0xFF, median3(s, a, b)
        elif marker == 0xFF and filt == 2:
            avg = (s + a + b) // 3
            h2[i], h1[i], samples[i] = avg & 0xFF, s & 0xFF, ((3 * b + avg) >> 2) & 0xFFFF
        else:
            h1[i] = h2[i] = s & 0xFF
    return samples + ref + h1 + h2 + [marker, marks]


def ref_spread(line_cal, comp):
    spreads = []
    for row in range(13):
        nodes = [(8 * line_cal[row] - comp[8 * row + col]) & 0xFFFF for col in range(8)]
        spreads.append((max(nodes) - min(nodes)) & 0xFF)
    return sum(spread - min(spreads) for spread in spreads) & 0xFF


def ref_raised(frame, palm, raised, hist):
    if frame <= 10:
        return raised, palm
    rows = [hist[r * 8:r * 8 + 8] for r in range(13)]
    anomaly = any(v == 255 for v in hist) or any(11 <= max(row) <= 59 for row in rows)
    if not anomaly:
        return 0, palm
    if palm == 0 and raised < 100:
        raised += 1
    return raised, palm


def toward_zero(a, b):
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b > 0) else -q


STATS_START = [0xA000 + k for k in range(12)]


def ref_noise(spread, palm, flag3, raised, peak, flags, frame, quiet, thr, diff):
    image = list(diff)
    neg_sum = s16(sum(v for v in image if v < -40))
    pos_sum = sum(v for v in image if v > 40) & 0xFFFF
    over30 = sum(v > 30 for v in image)
    block = list(STATS_START)
    block[7] = neg_sum & 0xFFFF
    block[8] = pos_sum
    state = {"feed": 0xFFFF, "delays": 0, "units": 0, "delay_feed": 0}

    def result():
        return [palm, raised, peak, flags, quiet, state["feed"], state["delays"], state["units"],
                state["delay_feed"], *block, *image]

    magnitude = -neg_sum
    if spread > 25:
        if neg_sum < -500 and magnitude > pos_sum:
            flags |= 1
            state.update(feed=0, delays=1, units=5000, delay_feed=0)
            peak = 6000
            return result()
        if neg_sum < -200 and magnitude > peak:
            peak = magnitude
    elif magnitude > pos_sum and neg_sum < -400:
        peak = 6000
    elif neg_sum < -200 and magnitude > peak:
        peak = magnitude
    if raised > 20 and palm == 0 and flag3 == 0 and pos_sum < 600:
        flags |= 1
        peak = 6000
        raised = 0
        return result()
    if over30 > 30 and not (flags & 8) and frame > 100:
        if palm < 10:
            palm = 60
    elif over30 > 10 and palm != 0 and palm < 10:
        palm = 60
    if palm:
        palm -= 1
    for row in range(13):
        cells = image[8 * row:8 * row + 8]
        total = 0
        for v in cells:
            total = s16(total + v)
        avg = toward_zero(total, 8)
        if max(cells) > 60:
            quiet = 0
        for col, v in enumerate(cells):
            if avg > 0:
                if v >= avg:
                    if flag3:
                        v -= avg
                    elif v < 60:
                        v -= toward_zero(avg, 2)
                elif v > 0:
                    v = 1
            elif v <= avg:
                v -= avg
            elif v < 0:
                v = -1
            image[8 * row + col] = s16(v)
    block[3] = thr
    block[4] = spread
    block[5] = palm
    block[6] = flag3
    block[9] = frame & 0xFFFF
    block[10] = frame >> 16
    block[11] = peak
    return result()


def ref_prox(pin, keys, port, state, hold, cands, diff):
    if state == 0:
        return [state, hold, port, 0, 0, 0]
    count = sum(1 for d in diff[:26 if keys else 34] if d >= 10)
    pulse = False
    if count >= 10 or (count >= 6 and state & 0x7F) or cands > 1:
        pulse = state == 0x80
        state, hold = 0x81, 20
    elif hold:
        hold -= 1
    else:
        pulse = state == 0x81
        state = 0x80
    if pulse:
        return [state, hold, port | (1 << pin), 1, 40, port & ~(1 << pin) & 0xFF]
    return [state, hold, port, 0, 0, 0]


VENDOR_EDGE_OFFSETS = (10, 0xF6, 10, 0xF6)


def s8(value):
    value &= 0xFF
    return value - 0x100 if value >> 7 else value


def ref_edge(offsets, axis, peak, inner, row, col):
    ratio = min(toward_zero(abs(inner) << 7, peak) if peak else 0, 127)
    far = (row if axis else col) != 0
    position = (256 - ratio if far else ratio) + s8(offsets[2 * axis + far])
    return max(0, min(256, position))


@needs_clang
class HostModules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.exe = Path(cls.tmp.name) / "driver"
        r = subprocess.run([CLANG, "-std=gnu11", "-O1", "-g", "-Wall", "-Wextra", "-Werror", *SANITIZE,
                            "-DHOST_TEST", "-I", str(APP / "include"), str(DRIVER), "-o", str(cls.exe)],
                           capture_output=True, text=True)
        if r.returncode:
            raise AssertionError(r.stderr)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_driver(self, lines):
        r = subprocess.run([str(self.exe)], input="\n".join(lines) + "\n", capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stderr, "")
        return [list(map(int, line.split())) for line in r.stdout.splitlines()]

    def test_signed_divide(self):
        rng = random.Random(1)
        cases = [(7, 0), (-7, 0), (0, 0), (INT_MIN, 0), (INT_MAX, 0), (INT_MIN, -1), (INT_MIN, 1), (INT_MIN, INT_MIN),
                 (INT_MAX, INT_MIN), (INT_MIN, INT_MAX), (7, 2), (-7, 2), (7, -2), (-7, -2), (1, 3), (-1, 3),
                 (0, -5), (INT_MAX, -1), (INT_MAX, 1), (INT_MAX, INT_MAX), (5, 5), (-5, 5), (255 * 3, 3)]
        cases += [(s32(rng.getrandbits(32)), s32(rng.getrandbits(rng.choice((3, 8, 16, 31, 32))))) for _ in range(3000)]
        out = self.run_driver([f"div {a & U32} {b & U32}" for a, b in cases])
        for (a, b), got in zip(cases, out):
            q, r = ref_div(a, b)
            self.assertEqual(got, [q, q, r, q, r], (a, b))
        self.assertEqual(out[0][3:], [0, 7])
        self.assertEqual(out[1][3:], [0, -7])
        self.assertEqual(out[5], [INT_MIN, INT_MIN, 0, INT_MIN, 0])

    def test_unsigned_divide(self):
        rng = random.Random(2)
        cases = [(7, 0), (0, 0), (U32, 0), (U32, 1), (U32, U32), (0, U32), (U32 - 1, U32), (2 ** 31, 2 ** 31 + 1),
                 (U32, 2 ** 31 + 1), (U32, 3), (2 ** 31, 1), (1, 2)]
        cases += [(rng.getrandbits(32), rng.getrandbits(rng.choice((2, 8, 16, 31, 32)))) for _ in range(3000)]
        out = self.run_driver([f"udiv {a} {b}" for a, b in cases])
        for (a, b), got in zip(cases, out):
            q, r = ref_udiv(a, b)
            self.assertEqual(got, [q, q, r], (a, b))

    def row_line(self, args):
        mark, neg, filt, rows, fsr, marker, row, samples, ref, h1, h2, marks = args
        return " ".join(map(str, ["row", mark, neg & 0xFFFF, filt, rows, fsr, marker, row, *samples, *ref, *h1, *h2,
                                  marks]))

    def check_rows(self, cases):
        out = self.run_driver([self.row_line(c) for c in cases])
        for args, got in zip(cases, out):
            self.assertEqual(got, ref_row(*args), args)
        return out

    def test_row_edge_cases(self):
        flat = [100] * 8
        base = dict(mark=12, neg=-12, filt=2, rows=13, fsr=10, marker=0, row=0, samples=flat, ref=flat, h1=flat,
                    h2=flat, marks=0)

        def case(**kw):
            d = dict(base, **kw)
            return tuple(d[k] for k in ("mark", "neg", "filt", "rows", "fsr", "marker", "row", "samples", "ref",
                                        "h1", "h2", "marks"))

        touch = [100] * 7 + [76]
        raised = [100] * 7 + [112]
        cases = [
            case(),
            case(row=0, samples=touch),
            case(row=12, samples=touch),
            case(row=5, samples=touch),
            case(row=5, samples=[100] * 7 + [77]),
            case(row=5, samples=raised),
            case(row=5, samples=[100] * 7 + [111]),
            case(row=5, samples=raised, neg=-40),
            case(row=5, samples=[100] * 7 + [140], neg=-40),
            case(row=12, rows=13, samples=touch, marks=1 << 3),
            case(row=0, rows=1, samples=touch),
            case(row=3, rows=0, samples=touch),
            case(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], ref=[9] * 8),
            case(fsr=1, row=4, samples=[0, 1, 2, 3, 250, 251, 254, 255], marker=0xFF),
            case(marker=0xFF, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1], h1=[255, 0, 255, 0, 1, 2, 3, 4],
                 h2=[255, 255, 0, 0, 9, 8, 7, 6]),
            case(marker=0xFF, filt=1, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1], h1=[255, 0, 255, 0, 1, 2, 3, 4],
                 h2=[255, 255, 0, 0, 9, 8, 7, 6]),
            case(marker=0xFF, filt=0, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1]),
            case(marker=0xFF, filt=3, row=2, samples=[0, 255, 255, 0, 3, 200, 7, 1]),
            case(marker=7, row=3, samples=touch),
            case(marker=3, row=3, samples=[1, 2, 3, 4, 5, 6, 7, 8], h1=[9] * 8, h2=[200] * 8),
            case(marker=2, row=3),
            case(marker=0xFF, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
            case(marker=0xFF, filt=1, row=12, samples=[300, 1000, 65535, 0, 256, 255, 32768, 32767]),
            case(row=6, samples=[100, 100, 100, 100, 100, 100, 100, 65535]),
            case(row=6, samples=[100, 100, 100, 100, 100, 100, 100, 32868]),
            case(mark=0, row=6),
            case(mark=255, neg=0x7FFF, row=6),
        ]
        out = self.check_rows(cases)
        self.assertEqual(out[1][-1], 0b11)
        self.assertEqual(out[2][-1], 0b11 << 11)
        self.assertEqual(out[3][-1], 0b111 << 4)
        self.assertEqual(out[4][-1], 0)
        self.assertEqual(out[10][-1], 1)

    def test_row_random(self):
        rng = random.Random(3)
        cases = []
        for _ in range(1500):
            rows = rng.choice((13, 13, 13, 1, 2, 20))
            row = rng.randrange(rows)
            byte = lambda: rng.choice((rng.randrange(256), rng.randrange(90, 120)))
            samples = [rng.choice((byte(), byte(), rng.getrandbits(16))) for _ in range(8)]
            cases.append((rng.choice((12, 0, 30)), rng.choice((-12, -40, 0, 5)), rng.choice((0, 1, 2, 2, 3)), rows,
                          rng.choice((1, 2, 5, 200)), rng.choice((0, row, max(row - 1, 0), row + 1, 0xFF)), row,
                          samples, [byte() for _ in range(8)], [byte() for _ in range(8)],
                          [byte() for _ in range(8)], rng.getrandbits(13)))
        self.check_rows(cases)

    def test_afe_loader(self):
        cases = [(6, 4, 20, 10, 12, 0, 339 & 0xFF, 339 >> 8), (6, 4, 20, 10, 12, 1, 0x34, 0x12),
                 (255, 255, 255, 255, 255, 255, 255, 255), (0, 0, 0, 0, 0, 0, 0, 0)]
        out = self.run_driver(["afe " + " ".join(map(str, c)) for c in cases])
        for (lo88, lo8a, hi88, lo6e, hi6e, c9c, t_lo, t_hi), got in zip(cases, out):
            self.assertEqual(got, [(c9c << 8) | lo8a, 0x122 if c9c else 0x102, t_lo | (t_hi << 8),
                                   (hi88 << 8) | lo88, (hi6e << 8) | lo6e])
        self.assertEqual(out[0], [0x0004, 0x102, 339, 0x1406, 0x0C0A])

    def test_int_release(self):
        modes = (0, 1, 2, 3, 6, 7, 0xA)
        cases = [(pin, mode, port) for pin in (2, 0, 7) for mode in modes for port in (0x00, 0xFF, 0x5A)]
        out = self.run_driver([f"release {pin} {mode} {port}" for pin, mode, port in cases])
        for (pin, mode, port), got in zip(cases, out):
            expected = port | (1 << pin) if mode == 0 else port & ~(1 << pin) & 0xFF if mode == 2 else port
            self.assertEqual(got, [expected], (pin, mode, port))

    def test_publish(self):
        cases = []
        for mode in (0, 1, 2, 3, 7, 0xC):
            for hook in (0, 1):
                for recal, sent, quiet in ((0x55, 0, 0), (0, 0x55, 6), (0, 0x55, 5), (0, 0, 6), (0x54, 0x55, 7),
                                           (0x55, 0x55, 6)):
                    cases.append((2, mode, 0x0F, hook, recal, sent, quiet))
        out = self.run_driver(["publish " + " ".join(map(str, c)) for c in cases])
        for (pin, mode, port, hook, recal, sent, quiet), got in zip(cases, out):
            calls = 1 if mode != 0 else 0
            if mode != 0 and hook:
                expected = [port, recal, sent, 0x11, 0x55, 0x66, calls]
            elif recal == 0x55 or (sent == 0x55 and quiet == 6):
                level = port & ~(1 << pin) if mode == 0 else port | (1 << pin)
                expected = [level & 0xFF, 0, 0, 0, 0, 0xAB, calls]
            else:
                expected = [port, recal, sent, 0x11, 0x55, 0x66, calls]
            self.assertEqual(got, expected, (mode, hook, recal, sent, quiet))

    def test_row_spread(self):
        rng = random.Random(4)
        cases = [([0] * 13, [0] * 104), ([255] * 13, [0] * 104), ([0] * 13, [255] * 104),
                 ([0] * 13, [0, 255] * 52), ([255] * 13, [255, 0] * 52),
                 ([20] * 13, [r * 3 + c for r in range(13) for c in range(8)]),
                 ([r * 19 for r in range(13)], [63 | 0xC0 * (c & 1) for r in range(13) for c in range(8)]),
                 ([40] * 13, [r * 20 for r in range(13) for c in range(8)]),
                 ([0] * 12 + [40], [0] * 96 + [0, 200, 0, 0, 0, 0, 0, 0])]
        for _ in range(500):
            cal = [rng.choice((rng.randrange(256), rng.randrange(15, 30))) for _ in range(13)]
            comp = [rng.choice((rng.randrange(256), rng.randrange(64), rng.randrange(20, 40))) for _ in range(104)]
            cases.append((cal, comp))
        out = self.run_driver(["spread " + " ".join(map(str, cal + comp)) for cal, comp in cases])
        for (cal, comp), got in zip(cases, out):
            self.assertEqual(got, [ref_spread(cal, comp)], (cal, comp))
        self.assertEqual(out[0], [0])
        self.assertEqual(out[3], [0])
        self.assertEqual(out[4], [0])
        self.assertEqual(out[5], [0])
        self.assertEqual(out[8], [200])
        wrap = self.run_driver(["spread " + " ".join(map(str, [2] * 13 + [26] + [11] * 7 + [16] * 96))])
        self.assertEqual(wrap, [[241]])

    def test_raised_map_counter(self):
        rng = random.Random(5)
        flat = [180] * 104
        low_row = [180] * 40 + [11, 59, 3, 0, 20, 30, 40, 50] + [180] * 56
        cases = [(10, 0, 5, [255] * 104), (11, 0, 5, [255] * 104), (11, 0, 5, flat), (11, 0, 100, [255] + flat[1:]),
                 (11, 0, 99, [255] + flat[1:]), (11, 3, 7, [255] + flat[1:]), (11, 3, 7, flat), (2 ** 32 - 1, 0, 0, low_row),
                 (11, 0, 0, [180] * 40 + [60] * 8 + [180] * 56), (11, 0, 0, [180] * 40 + [10] * 8 + [180] * 56),
                 (11, 0, 0, [180] * 40 + [0] * 8 + [180] * 56), (11, 0, 0, [180] * 96 + [59] * 8),
                 (11, 0, 0, [254] * 104), (0, 0, 9, flat), (11, 0, 255, [255] * 104)]
        for _ in range(500):
            hist = [rng.choice((180, 180, 180, rng.randrange(256), rng.randrange(8, 62))) for _ in range(104)]
            if rng.random() < 0.5:
                hist = [rng.randrange(60, 255) for _ in range(104)]
            cases.append((rng.choice((0, 10, 11, 500)), rng.choice((0, 0, 1, 60)), rng.choice((0, 20, 99, 100, 255)),
                          hist))
        out = self.run_driver(["raised " + " ".join(map(str, [f, p, r, *h])) for f, p, r, h in cases])
        for args, got in zip(cases, out):
            self.assertEqual(got, list(ref_raised(*args)), args[:3])
        self.assertEqual([o[0] for o in out[:9]], [5, 6, 0, 100, 100, 7, 0, 1, 0])

    def noise_line(self, c):
        *head, diff = c
        return " ".join(map(str, ["noise", *head, *[d & 0xFFFF for d in diff]]))

    def check_noise(self, cases):
        out = self.run_driver([self.noise_line(c) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, ref_noise(*c), c[:9])
        return out

    def noise_case(self, **kw):
        d = dict(spread=0, palm=0, flag3=0, raised=0, peak=1000, flags=0, frame=500, quiet=9, thr=37, diff=[0] * 104)
        d.update(kw)
        return tuple(d[k] for k in ("spread", "palm", "flag3", "raised", "peak", "flags", "frame", "quiet", "thr",
                                    "diff"))

    def test_noise_stat_cm_edges(self):
        case = self.noise_case
        palm = [50] * 32 + [0] * 72
        cases = [
            case(),
            case(spread=26, diff=[-100] * 8 + [0] * 96),
            case(spread=25, diff=[-100] * 8 + [0] * 96),
            case(spread=26, diff=[-100] * 5 + [0] * 99),
            case(spread=26, diff=[-100] * 5 + [100] * 6 + [0] * 93),
            case(spread=26, diff=[-41] * 5 + [0] * 99, peak=100),
            case(diff=[-41] * 10 + [0] * 94),
            case(diff=[-41] * 10 + [41] * 10 + [0] * 84),
            case(diff=[-50] * 5 + [0] * 99, peak=100),
            case(diff=[-50] * 5 + [0] * 99, peak=250),
            case(raised=21),
            case(raised=20),
            case(raised=21, palm=1),
            case(raised=21, flag3=1),
            case(raised=21, diff=[100] * 6 + [0] * 98),
            case(raised=21, diff=[100] * 5 + [99] + [0] * 98),
            case(diff=palm),
            case(diff=palm, frame=100),
            case(diff=palm, flags=8),
            case(diff=palm, palm=9),
            case(diff=palm, palm=10),
            case(diff=[50] * 11 + [0] * 93, palm=5),
            case(diff=[50] * 11 + [0] * 93, palm=0),
            case(diff=[50] * 10 + [0] * 94, palm=5),
            case(palm=1),
            case(diff=[61] + [0] * 103, quiet=7),
            case(diff=[60] + [0] * 103, quiet=7),
            case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96),
            case(diff=[20, 30, 40, 59, 60, 100, 5, -3] + [0] * 96, flag3=1),
            case(diff=[-20, -30, -5, -9, 4, 0, -1, 3] + [0] * 96),
            case(diff=[-7, -1, 0, 0, 0, 0, 0, 0] + [-9, 1, 0, 0, 0, 0, 0, 0] + [0] * 88),
            case(diff=[255] * 104),
            case(diff=[-255] * 104),
            case(diff=[-510] * 104, spread=26),
            case(diff=[32767, -32768] * 52),
            case(diff=[-32768] * 104, spread=200),
            case(diff=[700] * 104),
            case(spread=255, diff=[-300] * 2 + [0] * 102, peak=65535),
            case(frame=0x12345678, thr=45, spread=7, flag3=1, palm=30),
        ]
        out = self.check_noise(cases)
        self.assertEqual(out[1][3] & 1, 1)
        self.assertEqual(out[1][6:9], [1, 5000, 0])
        self.assertEqual(out[2][2], 6000)
        self.assertEqual(out[10][3] & 1, 1)
        self.assertEqual(out[16][0], 59)
        self.assertEqual(out[17][0], 0)

    def test_noise_statistics_block(self):
        case = self.noise_case
        block = lambda row: row[9:21]
        diff = [-60] * 3 + [70] * 2 + [0] * 99
        full = self.check_noise([case(diff=diff, frame=0x00031234, thr=41, spread=7, palm=30, peak=1000)])[0]
        self.assertEqual(block(full), [0xA000, 0xA001, 0xA002, 41, 7, 29, 0, (-180) & 0xFFFF, 140, 0x1234, 3, 1000])
        uneven = self.check_noise([case(diff=[-100] * 8 + [0] * 96, spread=26, frame=0x00031234)])[0]
        self.assertEqual(block(uneven), [0xA000 + k for k in range(7)] + [(-800) & 0xFFFF, 0]
                         + [0xA009, 0xA00A, 0xA00B])
        raised = self.check_noise([case(raised=21, diff=[70] * 2 + [-45] + [0] * 101)])[0]
        self.assertEqual(block(raised), [0xA000 + k for k in range(7)] + [(-45) & 0xFFFF, 140]
                         + [0xA009, 0xA00A, 0xA00B])
        self.assertEqual(raised[2], 6000)

    def test_noise_row_sum_wraps(self):
        row = [20000, 20000, -5000, 0, 0, 0, 0, 0]
        out = self.check_noise([self.noise_case(diff=row + [0] * 96)])[0]
        self.assertEqual(out[21:29], [20000, 20000, -5000 + 3817, 0, 0, 0, 0, 0])

    def test_noise_stat_cm_random(self):
        rng = random.Random(6)
        cases = []
        for _ in range(1500):
            kind = rng.random()
            if kind < 0.4:
                diff = [rng.randrange(-12, 13) for _ in range(104)]
            elif kind < 0.7:
                diff = [rng.choice((rng.randrange(-12, 13), rng.randrange(-300, 300))) for _ in range(104)]
            elif kind < 0.9:
                diff = [rng.randrange(-80, 120) for _ in range(104)]
            else:
                diff = [s16(rng.getrandbits(16)) for _ in range(104)]
            cases.append((rng.choice((0, 25, 26, 255)), rng.choice((0, 0, 1, 9, 10, 59, 60, 255)), rng.choice((0, 0, 1)),
                          rng.choice((0, 20, 21, 100, 255)), rng.choice((0, 1000, 6000, 65535)),
                          rng.getrandbits(8), rng.choice((0, 100, 101, 65536, 2 ** 32 - 1)), rng.randrange(256),
                          rng.randrange(256), diff))
        self.check_noise(cases)

    def test_proximity(self):
        rng = random.Random(7)
        near = [10] * 10 + [0] * 94
        keep = [10] * 6 + [0] * 98
        cases = [(2, 0, 0x0F, 0, 5, 3, near), (2, 0, 0x0F, 1, 0, 0, near), (2, 0, 0x0B, 0x80, 0, 0, near),
                 (2, 0, 0x0F, 0x81, 3, 0, near), (2, 0, 0x0F, 0x80, 0, 0, keep), (2, 0, 0x0F, 0x81, 0, 0, keep),
                 (2, 0, 0x0F, 0x01, 0, 0, keep), (2, 0, 0x0F, 0x81, 5, 0, keep[:5] + [0] * 99),
                 (2, 0, 0x0F, 0x81, 0, 0, [0] * 104), (2, 0, 0x0F, 0x80, 0, 0, [0] * 104),
                 (2, 0, 0x0F, 0x01, 0, 0, [0] * 104), (2, 0, 0x0F, 0x80, 0, 2, [0] * 104),
                 (2, 0, 0x0F, 0x80, 0, 1, [0] * 104), (2, 0, 0x0F, 0x80, 0, 0, [0] * 34 + [100] * 70),
                 (2, 0, 0x0F, 0x80, 0, 0, [0] * 24 + [10] * 10 + [0] * 70),
                 (2, 1, 0x0F, 0x80, 0, 0, [0] * 24 + [10] * 10 + [0] * 70),
                 (2, 0, 0x0F, 0x80, 0, 0, [9] * 104), (7, 0, 0xFF, 0x80, 0, 0, near), (0, 0, 0x00, 0x81, 0, 0, [0] * 104),
                 (2, 0, 0x0F, 0x80, 0, 0, [-32768] * 104), (2, 0, 0x0F, 0x80, 0, 0, [32767] * 104),
                 (2, 0, 0x0F, 0x80, 255, 0, [0] * 104)]
        for _ in range(1000):
            diff = [rng.choice((0, 0, rng.randrange(5, 15), s16(rng.getrandbits(16)))) for _ in range(104)]
            cases.append((rng.choice((2, 0, 7)), rng.choice((0, 0, 3)), rng.getrandbits(8),
                          rng.choice((0, 1, 0x80, 0x81, 0x7F, 0xFF)), rng.choice((0, 1, 20, 255)),
                          rng.choice((0, 1, 2, 6)), diff))
        out = self.run_driver(["prox " + " ".join(map(str, [*c[:6], *[d & 0xFFFF for d in c[6]]])) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, ref_prox(*c), c[:6])
        self.assertEqual(out[0], [0, 5, 0x0F, 0, 0, 0])
        self.assertEqual(out[1][:4], [0x81, 20, 0x0F, 0])
        self.assertEqual(out[2], [0x81, 20, 0x0F, 1, 40, 0x0B])
        self.assertEqual(out[8][:4], [0x80, 0, 0x0F, 1])

    def check_edges(self, cases):
        out = self.run_driver(["edge " + " ".join(str(v) for v in (*c[0], c[1], *c[2:])) for c in cases])
        for c, got in zip(cases, out):
            self.assertEqual(got, [ref_edge(c[0], *c[2:])], c)
        return [got[0] for got in out]

    def test_edge_vendor_offsets(self):
        v = VENDOR_EDGE_OFFSETS
        cases = [(v, 0, 0, 100, 50, 5, 0), (v, 0, 0, 100, 50, 5, 7), (v, 0, 1, 100, 50, 0, 3),
                 (v, 0, 1, 100, 50, 12, 3), (v, 0, 0, 100, -50, 0, 0), (v, 0, 0, 100, 0, 0, 7),
                 (v, 0, 1, 100, 0, 0, 0), (v, 0, 1, 100, 0, 12, 7), (v, 0, 0, 100, 100, 0, 0),
                 (v, 0, 0, 100, 1000, 0, 7), (v, 0, 1, 100, -1000, 12, 0), (v, 0, 0, 0, 50, 0, 0),
                 (v, 0, 0, 0, 50, 0, 7), (v, 0, 1, 0, 50, 12, 0), (v, 0, 0, -100, 50, 0, 0),
                 (v, 0, 0, -100, 50, 0, 7), (v, 0, 0, 100, -32768, 0, 0), (v, 0, 0, 1, 32767, 0, 7)]
        out = self.check_edges(cases)
        self.assertEqual(out[:4], [64 + 10, 256 - 64 - 10, 64 + 10, 256 - 64 - 10])
        self.assertEqual(out[4], 64 + 10)
        self.assertEqual(out[5:8], [246, 10, 246])
        self.assertEqual(out[8:11], [127 + 10, 256 - 127 - 10, 256 - 127 - 10])
        self.assertEqual(out[11:14], [10, 246, 246])
        self.assertEqual(out[14:16], [0, 256])
        self.assertEqual(out[16:], [127 + 10, 256 - 127 - 10])

    def test_edge_mirror_follows_axis(self):
        v = (0, 0, 0, 0)
        cases = [(v, 0, axis, 80, 20, row, col) for axis in (0, 1) for row in (0, 1, 6, 12) for col in (0, 1, 3, 7)]
        out = self.check_edges(cases)
        for c, got in zip(cases, out):
            far = c[5] if c[2] else c[6]
            self.assertEqual(got, 256 - 32 if far else 32, c)

    def test_edge_offsets_signed_and_clamped(self):
        cases = []
        for offset in (0, 1, 0x7F, 0x80, 0x81, 0xF6, 0xFF):
            for axis in (0, 1):
                for far in (0, 1):
                    offsets = [0x55, 0x66, 0x77, 0x88]
                    offsets[2 * axis + far] = offset
                    row, col = (12 * far, 4) if axis else (4, 7 * far)
                    for inner in (0, 40, 400):
                        cases.append((tuple(offsets), 0xAA, axis, 100, inner, row, col))
        out = self.check_edges(cases)
        self.assertEqual(min(out), 0)
        self.assertEqual(max(out), 256)

    def test_edge_ignores_r0(self):
        v = VENDOR_EDGE_OFFSETS
        out = self.check_edges([(v, r0, 0, 90, 30, 3, 7) for r0 in (0, 10, 0xF6, 0xFF)])
        self.assertEqual(len(set(out)), 1)
        self.assertEqual(out[0], 256 - (30 * 128 // 90) - 10)

    def test_edge_axis_of_length_one(self):
        offsets = (3, 0xF0, 5, 0xE0)
        cases = [(offsets, 0xF0, 0, 100, 50, 4, 0), (offsets, 0xE0, 1, 100, 50, 0, 4)]
        self.assertEqual(self.check_edges(cases), [64 + 3, 64 + 5])

    def test_edge_inner_minimum(self):
        v = VENDOR_EDGE_OFFSETS
        cases = [(v, 0, 0, 32767, -32768, 0, 0), (v, 0, 1, 250, -32768, 12, 0), (v, 0, 0, -32768, -32768, 0, 0),
                 (v, 0, 0, -32768, -32768, 0, 7), (v, 0, 0, -1, -32768, 0, 0)]
        self.assertEqual(self.check_edges(cases), [127 + 10, 256 - 127 - 10, 0, 256, 0])

    def test_edge_random(self):
        rng = random.Random(11)
        cases = []
        for _ in range(3000):
            axis = rng.randrange(2)
            far = rng.randrange(2)
            row, col = rng.randrange(13), rng.randrange(8)
            if axis:
                row = 12 * far
            else:
                col = 7 * far
            peak = rng.choice((0, rng.randrange(1, 600), s16(rng.getrandbits(16))))
            inner = rng.choice((0, rng.randrange(-600, 600), s16(rng.getrandbits(16))))
            offsets = tuple(rng.choice((10, 0xF6, rng.getrandbits(8))) for _ in range(4))
            cases.append((offsets, rng.getrandbits(8), axis, peak, inner, row, col))
        self.check_edges(cases)


if __name__ == "__main__":
    unittest.main()

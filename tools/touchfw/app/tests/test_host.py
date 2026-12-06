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


if __name__ == "__main__":
    unittest.main()

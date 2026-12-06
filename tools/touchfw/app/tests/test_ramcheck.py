import unittest

from support import APP
import ramcheck


class RamCheck(unittest.TestCase):
    def test_parse(self):
        decls = ramcheck.parse("#define A RAM_U8(0x20000001)\n#define B RAM_BYTES(0x20000010, 81)\nint x;\n")
        self.assertEqual(decls, [ramcheck.Declaration("A", 0x20000001, 1), ramcheck.Declaration("B", 0x20000010, 81)])
        with self.assertRaises(ValueError):
            ramcheck.parse("#define C RAM_U16(20000002)\n")
        with self.assertRaises(ValueError):
            ramcheck.parse("#define C RAM_BYTES(0x20000002)\n")

    def test_rules(self):
        cases = {
            "not aligned": "#define A RAM_U32(0x20000002)",
            "outside the allowed": "#define A RAM_U8(0x20000100)",
            "overlaps": "#define A RAM_U16(0x20000000)\n#define B RAM_U8(0x20000001)",
            "more than once": "#define A RAM_U8(0x20000000)\n#define A RAM_U8(0x20000004)",
        }
        for text, source in cases.items():
            problems = ramcheck.check(ramcheck.parse(source))
            self.assertTrue(any(text in p for p in problems), (text, problems))
        self.assertTrue(ramcheck.check(ramcheck.parse("#define A RAM_BYTES(0x20000060, 0x11)")))

    def test_ram_h_is_clean(self):
        decls = ramcheck.parse((APP / "include" / "ram.h").read_text())
        self.assertTrue(decls)
        self.assertEqual(ramcheck.check(decls), [])


if __name__ == "__main__":
    unittest.main()

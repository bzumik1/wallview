import struct
import tempfile
import unittest
from unittest import mock
from pathlib import Path

from support import needs_clang
import build
import isa
import link
import pack
import rom

ALT_TABLES = 0x1604 + 0x178
ALT_TABLE_WORDS = ([0x40001011] * 4 + [0x40001040] * 4 + [0x40001044 + 4 * k for k in range(8)]
                   + [0x40001048 + 4 * k for k in range(5)] + [0x40001040] * 11)


class Configuration(unittest.TestCase):
    def startup_cfg(self):
        image = bytearray(0x100)
        constants = build.startup_constants()
        for name, offset in build.STARTUP_CFG.items():
            image[0x10 + offset] = constants[name]
        return image

    def test_row_count_fits_the_map(self):
        image = self.startup_cfg()
        for rows, problems in ((13, 0), (1, 0), (14, 1), (255, 1)):
            image[0x10 + build.CFG_ROWS] = rows
            self.assertEqual(len(build.cfg_problems(image, 0x10)), problems, rows)

    def test_start_up_constants_follow_the_cfg(self):
        for offset in build.STARTUP_CFG.values():
            image = self.startup_cfg()
            image[0x10 + build.CFG_ROWS] = 13
            image[0x10 + offset] += 1
            self.assertEqual(len(build.cfg_problems(image, 0x10)), 1, offset)


@needs_clang
class Build(unittest.TestCase):
    def test_variants(self):
        images = {}
        for variant in build.VARIANTS:
            with tempfile.TemporaryDirectory() as tmp:
                summary, report = build.build(variant, tmp)
                self.assertTrue(summary["pass"], "\n".join(report))
                self.assertIn("runtime helpers needed: none", report)
                self.assertTrue(any(line.strip().startswith("rom_secondary_scan ") for line in report),
                                "cfg[0x21] must be read at run time, not folded by the compiler")
                for entry in ("rom_baseline_drift", "rom_key_handler", "rom_detect", "rom_frame_period", "rom_trk_cost",
                              "rom_trk_assign", "rom_trk_update", "rom_smooth", "rom_gesture", "rom_report_build",
                              "rom_publish_hook", "rom_delay", "rom_deep_sleep", "rom_mode6_stream"):
                    self.assertTrue(any(line.strip().startswith(entry + " ") for line in report), entry)
                self.assertLessEqual(summary["stack_peak"], summary["stack_budget"])
                with open(summary["image"], "rb") as f:
                    images[variant] = f.read()
        for data in images.values():
            self.assertEqual(len(data), pack.IMAGE_SIZE)
            self.assertEqual(struct.unpack_from("<I", data, 0)[0], pack.INITIAL_SP)
            self.assertEqual(list(struct.unpack_from("<32I", data, ALT_TABLES)), ALT_TABLE_WORDS)
        differing = [k for k in range(pack.IMAGE_SIZE) if images["vendor"][k] != images["S"][k]]
        self.assertEqual([k for k in differing if k < pack.CHECKSUM_AT], [0x1604 + 0xAE, 0x1604 + 0xB2])


@needs_clang
class AckWait(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with tempfile.TemporaryDirectory() as tmp:
            build.build("vendor", tmp)
            data = (Path(tmp) / "app.o").read_bytes()
        linked = link.link_object(data, rom.symbols())
        cls.image = bytes(pack.pack(bytes(linked.image)))
        cls.functions = linked.functions
        cls.address, cls.size = linked.functions[isa.ACK_WAIT]
        cls.loop, _ = isa.ack_loop(cls.image, cls.address, cls.size)

    def mutated(self, offset, old, new, fmt):
        image = bytearray(self.image)
        self.assertEqual(struct.unpack_from(fmt, image, offset)[0], old)
        struct.pack_into(fmt, image, offset, new)
        return isa.ack_wait_check(bytes(image), self.functions)[1]

    def literal(self, value):
        address, size = self.functions["publish"]
        start = (address + 3) & ~3
        found = [a for a in range(start, address + size, 4)
                 if struct.unpack_from("<I", self.image, a)[0] == value]
        self.assertEqual(len(found), 1, hex(value))
        return found[0]

    def instruction(self, text):
        index = self.loop["listing"].index(text)
        return self.loop["head"] + 2 * index

    def test_built_loop_passes(self):
        lines, problems = isa.ack_wait_check(self.image, self.functions)
        self.assertEqual(problems, [])
        self.assertIn("10 cycles per pass", lines[1])
        self.assertEqual(len(self.loop["listing"]), 7)

    def test_bound_change_fails(self):
        problems = self.mutated(self.literal(isa.ACK_PASSES), isa.ACK_PASSES, isa.ACK_PASSES + 1, "<I")
        self.assertTrue(any("37501 reads" in p for p in problems), problems)

    def test_other_address_fails(self):
        problems = self.mutated(self.instruction("ldrb r1, [r7]"), 0x7839, 0x7879, "<H")
        self.assertTrue(any("RAM reads" in p for p in problems), problems)

    def test_extra_load_fails(self):
        problems = self.mutated(self.instruction("cmp r1, #0xab"), 0x29AB, 0x7839, "<H")
        self.assertTrue(any("11 cycles per pass" in p for p in problems), problems)
        self.assertTrue(any("exactly one ldrb" in p for p in problems), problems)

    def test_halfword_load_fails(self):
        problems = self.mutated(self.instruction("ldrb r1, [r7]"), 0x7839, 0x8839, "<H")
        self.assertTrue(any("exactly one ldrb" in p for p in problems), problems)
        self.assertTrue(any("RAM reads" in p for p in problems), problems)

    def test_other_compare_constant_fails(self):
        for constant in (isa.ACK_OTHER, isa.ACK_NEAR, 0):
            problems = self.mutated(self.instruction("cmp r1, #0xab"), 0x29AB, 0x2900 | constant, "<H")
            self.assertTrue(any("reads in" in p for p in problems), (constant, problems))

    def test_inverted_exit_fails(self):
        branch = next(text for text in self.loop["listing"] if text.startswith("beq "))
        address = self.instruction(branch)
        encoded = struct.unpack_from("<H", self.image, address)[0]
        problems = self.mutated(address, encoded, encoded | 0x0100, "<H")
        self.assertTrue(any("1 reads in 1 passes, expected 37500" in p for p in problems), problems)

    def test_fetch_word_count_fails(self):
        self.assertEqual(self.loop["words"], isa.ACK_FETCH_WORDS)
        for words in (isa.ACK_FETCH_WORDS - 1, isa.ACK_FETCH_WORDS + 1):
            with mock.patch.object(isa, "ACK_FETCH_WORDS", words):
                problems = isa.ack_wait_check(self.image, self.functions)[1]
            self.assertEqual(problems, [f"ack_wait: the loop spans {isa.ACK_FETCH_WORDS} fetch words, expected {words}"])

    def test_loop_across_a_flash_line_fails(self):
        self.assertEqual(self.loop["head"] // isa.ACK_LINE_BYTES, (self.loop["end"] - 1) // isa.ACK_LINE_BYTES)
        with mock.patch.object(isa, "ACK_LINE_BYTES", 8):
            problems = isa.ack_wait_check(self.image, self.functions)[1]
        self.assertEqual(len(problems), 1)
        self.assertIn("crosses a 8-byte flash line", problems[0])

    def test_missing_function_fails(self):
        functions = {k: v for k, v in self.functions.items() if k != isa.ACK_WAIT}
        self.assertEqual(isa.ack_wait_check(self.image, functions)[1], ["ack_wait: not a function of the image"])


class ReservedRegisters(unittest.TestCase):
    def scan(self, name, *halfwords):
        code = struct.pack(f"<{len(halfwords)}H", *halfwords)
        symbols = [{"name": "$t", "shndx": 1, "value": 0}]
        return isa.scan(code, None, symbols, [link.Placement(name, 1, 0, len(code))])[1]

    def test_write_outside_the_reset_fails(self):
        for halfword, text in ((0x4689, "mov sb, r1"), (0x4480, "add r8, r0")):
            self.assertEqual(self.scan(".text.fake", halfword), [
                f"0x0000 {text}: write to r8-r10, which hold the constants of irq3_afe from the reset on (.text.fake)"])

    def test_reads_and_the_nop_pass(self):
        self.assertEqual(self.scan(".text.fake", 0x4640, 0x46C0, 0x4652, 0x4448, 0x4549), [])

    def test_reset_handler_may_write(self):
        self.assertEqual(self.scan(".text.reset_handler", 0x4689, 0x4480), [])


if __name__ == "__main__":
    unittest.main()

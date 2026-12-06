import struct
import tempfile
import unittest

from support import needs_clang
import build
import pack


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
                              "rom_trk_assign", "rom_trk_update", "rom_smooth", "rom_gesture"):
                    self.assertTrue(any(line.strip().startswith(entry + " ") for line in report), entry)
                self.assertLessEqual(summary["stack_peak"], summary["stack_budget"])
                with open(summary["image"], "rb") as f:
                    images[variant] = f.read()
        for data in images.values():
            self.assertEqual(len(data), pack.IMAGE_SIZE)
            self.assertEqual(struct.unpack_from("<I", data, 0)[0], pack.INITIAL_SP)
        differing = [k for k in range(pack.IMAGE_SIZE) if images["vendor"][k] != images["S"][k]]
        self.assertEqual([k for k in differing if k < pack.CHECKSUM_AT], [0x1604 + 0xAE, 0x1604 + 0xB2])


if __name__ == "__main__":
    unittest.main()

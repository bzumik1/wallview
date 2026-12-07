import struct
import sys
import unittest

from support import APP
import pack

sys.path.insert(0, str(APP.parent))
from cstimg import checksum

CODE = [(0x54, 0x100)]
DOCUMENTED_TRAILER = bytes.fromhex(
    "5b5a3535a5a5caca8877665544332211"
    "0d000800" "e001e001" "dc5fcaca" "02030000" "014ba800" "01000003")


def image(reset=0x55):
    out = bytearray(pack.IMAGE_SIZE)
    struct.pack_into("<I", out, 0, pack.INITIAL_SP)
    for slot in pack.HANDLER_SLOTS:
        struct.pack_into("<I", out, 4 * slot, 0x61)
    struct.pack_into("<I", out, 4, reset)
    out[pack.TRAILER_AT:pack.CHECKSUM_AT] = pack.TRAILER
    return out


class Pack(unittest.TestCase):
    def test_trailer_matches_touch_firmware_3(self):
        self.assertEqual(pack.TRAILER, DOCUMENTED_TRAILER)
        self.assertEqual(len(pack.TRAILER), pack.CHECKSUM_AT - pack.TRAILER_AT)

    def test_checksum_written(self):
        packed = pack.pack(image())
        word, = struct.unpack_from("<I", packed, pack.CHECKSUM_AT)
        self.assertEqual(word, checksum(packed))
        self.assertEqual(word, (0x55 + sum(struct.unpack_from("<1919I", packed, 0))) & 0xFFFFFFFF)
        self.assertEqual(pack.check_image(packed, CODE), [])

    def test_refusals(self):
        with self.assertRaises(pack.PackError):
            pack.pack(bytes(pack.IMAGE_SIZE - 4))
        dirty = image()
        dirty[pack.CHECKSUM_AT] = 1
        with self.assertRaises(pack.PackError):
            pack.pack(dirty)

    def test_detects_damage(self):
        packed = bytearray(pack.pack(image()))
        packed[0x80] ^= 1
        self.assertIn("checksum word does not match", pack.check_image(bytes(packed), CODE))
        trailer = image()
        trailer[pack.TRAILER_AT + 3] ^= 0xFF
        self.assertTrue(any("markers" in p for p in pack.check_image(pack.pack(trailer), CODE)))
        build_id = image()
        build_id[pack.BUILD_ID_AT] = 7
        self.assertTrue(any("build id" in p for p in pack.check_image(pack.pack(build_id), CODE)))


class Vectors(unittest.TestCase):
    def problems(self, edit):
        out = image()
        edit(out)
        return pack.check_vectors(out, CODE)

    def test_clean(self):
        self.assertEqual(self.problems(lambda b: None), [])

    def test_each_rule(self):
        cases = {
            "initial SP": lambda b: struct.pack_into("<I", b, 0, 0x20000400),
            "reset vector is zero": lambda b: struct.pack_into("<I", b, 4, 0),
            "lacks the Thumb bit": lambda b: struct.pack_into("<I", b, 4, 0x54),
            "placed code": lambda b: struct.pack_into("<I", b, 4, 0x201),
            "must be zero": lambda b: struct.pack_into("<I", b, 8, 0x55),
        }
        for text, edit in cases.items():
            self.assertTrue(any(text in p for p in self.problems(edit)), text)

    def test_every_handler_slot_set(self):
        for slot, name in pack.HANDLER_SLOTS.items():
            for word, text in ((0, f"{name} vector is zero"), (0x60, "lacks the Thumb bit"),
                               (0x101, "placed code")):
                problems = self.problems(lambda b: struct.pack_into("<I", b, 4 * slot, word))
                self.assertTrue(any(text in p for p in problems), (name, text, problems))


if __name__ == "__main__":
    unittest.main()

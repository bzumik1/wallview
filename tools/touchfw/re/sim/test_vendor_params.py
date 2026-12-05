import struct
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "sim"))

from system import IMAGES, load_vendor_params

CFG = 0x1604
TX_POINTERS = 0x16CC
RX_POINTERS = 0x172C
CHANNEL_POINTERS = 0x1754


def derive(flash):
    cfg = flash[CFG:CFG + 0xC8]
    rows, columns = cfg[0x06], cfg[0x04]
    word = lambda base, i: struct.unpack_from("<I", flash, base + 4 * i)[0]
    return {
        "tx": [[word(TX_POINTERS, i), cfg[0x32 + i]] for i in range(rows)],
        "rx": [[word(RX_POINTERS, i), cfg[0x4A + i]] for i in range(columns)],
        "channels": [word(CHANNEL_POINTERS, i) for i in range(columns)],
        "int_bit": cfg[0x26],
        "i2c_address": cfg[0x96],
    }


class VendorParams(unittest.TestCase):
    def test_parameters_match_the_local_images(self):
        wiring = load_vendor_params()["wiring"]
        for name, path in IMAGES.items():
            with self.subTest(image=name):
                if not Path(path).is_file():
                    self.skipTest(f"{path} missing (local images only)")
                self.assertEqual(derive(Path(path).read_bytes()), wiring)


if __name__ == "__main__":
    unittest.main()
